use super::*;

impl VibexWorkbench {
    pub(in crate::app) fn create_sidebar_folder_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: Option<String>,
        workspace_id: Option<String>,
        parent_folder_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.create_sidebar_folder(project_id, workspace_id, parent_folder_id, window, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let preferred_name = locale::text("New Folder", "新建文件夹", "新建資料夾");
        let Some(default_name) = view.organization.next_available_folder_name_for_workspace(
            preferred_name,
            project_id.as_deref(),
            workspace_id.as_deref(),
            parent_folder_id.as_deref(),
        ) else {
            return;
        };
        let reveal_parent_id = parent_folder_id
            .as_ref()
            .filter(|id| view.organization.collapsed_folder_ids.contains(id.as_str()))
            .cloned();
        let reveal_project_id = project_id
            .as_ref()
            .filter(|id| view.collapsed_project_ids.contains(*id))
            .cloned();
        let Ok((created_folder_id, _)) = self.enqueue_sidebar_mutation_for_runtime_with_ids(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::CreateFolder {
                name: default_name,
                project_id,
                workspace_id,
                parent_folder_id,
            },
            cx,
        ) else {
            return;
        };
        if let Some(parent_id) = reveal_parent_id {
            let _ = self.enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed {
                    folder_id: parent_id,
                    collapsed: false,
                },
                cx,
            );
        }
        if let Some(project_id) = reveal_project_id {
            let _ = self.enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed {
                    project_id,
                    collapsed: false,
                },
                cx,
            );
        }
        self.begin_sidebar_folder_rename_for_runtime(
            runtime_id.to_string(),
            created_folder_id,
            window,
            cx,
        );
    }

    pub(in crate::app) fn delete_sidebar_folder_for_runtime(
        &mut self,
        runtime_id: &str,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.delete_sidebar_folder(folder_id, cx);
            return;
        }
        if self
            .enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::DeleteFolder {
                    folder_id: folder_id.to_string(),
                },
                cx,
            )
            .is_err()
        {
            return;
        }
        if self.sidebar_rename_runtime_matches(runtime_id)
            && matches!(
                &self.sidebar_rename_target,
                Some(SidebarRenameTarget::Folder(target_id)) if target_id == folder_id
            )
        {
            self.sidebar_rename_target = None;
            self.sidebar_rename_runtime_id = None;
            self.sidebar_rename_error = None;
        }
        self.clear_sidebar_context_menu_target(cx);
        cx.notify();
    }

    pub(in crate::app) fn confirm_delete_sidebar_folder_for_runtime(
        &mut self,
        runtime_id: String,
        folder_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.confirm_delete_sidebar_folder(folder_id, window, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(&runtime_id);
        if !view.organization.folder_contains_items(&folder_id) {
            self.delete_sidebar_folder_for_runtime(&runtime_id, &folder_id, cx);
            return;
        }
        let Some(folder_name) = view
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
            let runtime_id = runtime_id.clone();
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
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_sidebar_folder_for_runtime(&runtime_id, &folder_id, cx);
                    });
                    true
                })
        });
    }

    pub(in crate::app) fn set_sidebar_folder_auto_archive_after_days_for_runtime(
        &mut self,
        runtime_id: &str,
        folder_id: &str,
        days: Option<u8>,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.set_sidebar_folder_auto_archive_after_days(folder_id, days, cx);
            return;
        }
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetFolderAutoArchive {
                folder_id: folder_id.to_string(),
                days,
            },
            cx,
        );
    }

    pub(in crate::app) fn archive_sidebar_folder_for_runtime(
        &mut self,
        runtime_id: &str,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.archive_sidebar_folder(folder_id, cx);
            return;
        }
        let mut view = self.sidebar_organization_view_for_runtime(runtime_id);
        let Some(archived) = view
            .organization
            .archive_folder(folder_id, unix_timestamp_ms())
        else {
            return;
        };
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::DeleteFolder {
                folder_id: folder_id.to_string(),
            },
            cx,
        );
        self.clear_sidebar_context_menu_target(cx);
        if !archived.session_ids.is_empty() {
            self.archive_sessions_for_runtime(runtime_id, archived.session_ids, cx);
        }
    }

    pub(in crate::app) fn toggle_session_pin_for_runtime(
        &mut self,
        runtime_id: &str,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.toggle_session_pin(session_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let pinned = !view.pinned_session_ids.contains(session_id.as_str());
        self.set_sessions_pinned_for_runtime(
            runtime_id,
            std::slice::from_ref(&session_id.as_str().to_string()),
            pinned,
            cx,
        );
    }

    pub(in crate::app) fn set_sessions_pinned_for_runtime(
        &mut self,
        runtime_id: &str,
        session_ids: &[String],
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.set_sessions_pinned(session_ids, pinned, cx);
            return;
        }
        for session_id in session_ids {
            let _ = self.enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetSessionPinned {
                    session_id: session_id.clone(),
                    pinned,
                },
                cx,
            );
        }
    }

    pub(in crate::app) fn set_auto_continue_enabled_for_runtime(
        &mut self,
        runtime_id: &str,
        session_id: VibexSessionId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.set_auto_continue_enabled(session_id, enabled, cx);
            return;
        }
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetSessionAutoContinue {
                session_id: session_id.as_str().to_string(),
                enabled,
            },
            cx,
        );
    }

    pub(in crate::app) fn set_auto_continue_enabled_for_sessions_for_runtime(
        &mut self,
        runtime_id: &str,
        session_ids: &[String],
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.set_auto_continue_enabled_for_sessions(session_ids, enabled, cx);
            return;
        }
        for session_id in session_ids {
            let _ = self.enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetSessionAutoContinue {
                    session_id: session_id.clone(),
                    enabled,
                },
                cx,
            );
        }
    }

    pub(in crate::app) fn set_project_auto_continue_enabled_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: ProjectId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.set_project_auto_continue_enabled(project_id, enabled, cx);
            return;
        }
        let session_ids = self
            .sidebar_mirrors
            .get(runtime_id)
            .map(|mirror| {
                mirror
                    .sessions
                    .iter()
                    .filter(|session| session.project_id == project_id)
                    .map(|session| session.id.as_str().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.set_auto_continue_enabled_for_sessions_for_runtime(
            runtime_id,
            &session_ids,
            enabled,
            cx,
        );
    }

    pub(in crate::app) fn toggle_session_group_pin_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.toggle_session_group_pin(group_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let pinned = !view.organization.group_is_pinned(group_id);
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupPinned {
                group_id: group_id.to_string(),
                pinned,
            },
            cx,
        );
    }

    pub(in crate::app) fn set_session_group_auto_continue_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.set_session_group_auto_continue(group_id, enabled, cx);
            return;
        }
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupAutoContinue {
                group_id: group_id.to_string(),
                enabled,
            },
            cx,
        );
    }

    pub(in crate::app) fn dissolve_session_group_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.dissolve_session_group(group_id, cx);
            return;
        }
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup {
                group_id: group_id.to_string(),
            },
            cx,
        );
        self.clear_sidebar_context_menu_target(cx);
    }

    pub(in crate::app) fn confirm_delete_session_group_for_runtime(
        &mut self,
        runtime_id: String,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.confirm_delete_session_group(group_id, window, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(&runtime_id);
        let Some(members) = view
            .organization
            .group(&group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return;
        };
        if members.is_empty() {
            self.dissolve_session_group_for_runtime(&runtime_id, &group_id, cx);
            return;
        }
        let locale = self.resolved_locale();
        let strings = self.strings();
        let entity = cx.weak_entity();
        let count = members.len();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let runtime_id = runtime_id.clone();
            let group_id = group_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(sidebar_delete_sessions_title(locale, count))
                .child(sidebar_delete_group_description(locale, count))
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-group-delete")
                                    .secondary()
                                    .label(strings.sidebar_cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-group-delete")
                                    .danger()
                                    .label(strings.sidebar_delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_session_group_for_runtime(&runtime_id, &group_id, cx);
                    });
                    true
                })
        });
    }

    pub(in crate::app) fn delete_session_group_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.delete_session_group(group_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let Some(members) = view
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return;
        };
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup {
                group_id: group_id.to_string(),
            },
            cx,
        );
        self.clear_sidebar_context_menu_target(cx);
        for session_id in members {
            if let Ok(session_id) = VibexSessionId::parse(&session_id) {
                self.delete_session_for_runtime(runtime_id, session_id, cx);
            }
        }
    }

    pub(in crate::app) fn archive_session_group_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.archive_session_group(group_id, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let Some(members) = view
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return;
        };
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup {
                group_id: group_id.to_string(),
            },
            cx,
        );
        self.clear_sidebar_context_menu_target(cx);
        if !members.is_empty() {
            self.archive_sessions_for_runtime(runtime_id, members, cx);
        }
    }

    pub(in crate::app) fn add_sessions_to_group_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.add_sessions_to_group_from_menu(group_id, session_ids, cx);
            return;
        }
        let mut view = self.sidebar_organization_view_for_runtime(runtime_id);
        let session_workspaces = self.sidebar_session_workspaces_for_runtime(runtime_id);
        if !view
            .organization
            .add_sessions_to_group(group_id, session_ids, &session_workspaces)
        {
            return;
        }
        let next_members = view
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
            .unwrap_or_default();
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers {
                group_id: group_id.to_string(),
                session_ids: next_members,
            },
            cx,
        );
    }

    pub(in crate::app) fn remove_sessions_from_groups_for_runtime(
        &mut self,
        runtime_id: &str,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.remove_sessions_from_groups_from_menu(session_ids, cx);
            return;
        }
        let mut view = self.sidebar_organization_view_for_runtime(runtime_id);
        let memberships = session_ids
            .iter()
            .filter_map(|session_id| {
                view.organization
                    .group_of_session(session_id)
                    .map(|group_id| (group_id.to_string(), session_id.clone()))
            })
            .collect::<Vec<_>>();
        let mut changed_groups = BTreeSet::new();
        for (group_id, session_id) in memberships {
            if view
                .organization
                .remove_sessions_from_group(&group_id, std::slice::from_ref(&session_id))
            {
                changed_groups.insert(group_id);
            }
        }
        for group_id in changed_groups {
            let next_members = view
                .organization
                .group(&group_id)
                .map(|group| group.member_session_ids.clone())
                .unwrap_or_default();
            let _ = self.enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers {
                    group_id,
                    session_ids: next_members,
                },
                cx,
            );
        }
    }

    pub(in crate::app) fn reorder_group_members_for_runtime(
        &mut self,
        runtime_id: &str,
        group_id: &str,
        moving_ids: &[String],
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.reorder_group_members(group_id, moving_ids, target_id, after, cx);
            return;
        }
        let mut view = self.sidebar_organization_view_for_runtime(runtime_id);
        if !view
            .organization
            .reorder_group_members(group_id, moving_ids, target_id, after)
        {
            cx.notify();
            return;
        }
        let next_members = view
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
            .unwrap_or_default();
        let _ = self.enqueue_sidebar_mutation_for_runtime(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers {
                group_id: group_id.to_string(),
                session_ids: next_members,
            },
            cx,
        );
    }

    pub(in crate::app) fn rename_session_for_runtime(
        &mut self,
        runtime_id: &str,
        session_id: VibexSessionId,
        title: String,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.rename_session(session_id, title, cx);
            return;
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(runtime_id) else {
            self.cancel_sidebar_rename(cx);
            return;
        };
        self.sidebar_mirrors
            .rename_session(runtime_id, &session_id, &title);
        self.sidebar_store.invalidate_projection(runtime_id);
        self.sidebar_rename_target = None;
        self.sidebar_rename_runtime_id = None;
        self.sidebar_rename_error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .rename_session(MutationRequest::new(RenameAgentSessionRequest {
                    session_id,
                    title,
                }))
                .await
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let _ = runner.await;
            },
        )
        .detach();
    }

    pub(in crate::app) fn rename_project_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: ProjectId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.rename_project(project_id, name, cx);
            return;
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(runtime_id) else {
            self.cancel_sidebar_rename(cx);
            return;
        };
        self.sidebar_mirrors
            .rename_project(runtime_id, &project_id, &name);
        self.sidebar_store.invalidate_projection(runtime_id);
        self.sidebar_rename_target = None;
        self.sidebar_rename_runtime_id = None;
        self.sidebar_rename_error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .workspace()
                .rename_project(MutationRequest::new(RenameProjectRequest {
                    project_id,
                    name,
                }))
                .await
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let _ = runner.await;
            },
        )
        .detach();
    }

    pub(in crate::app) fn archive_session_for_runtime(
        &mut self,
        runtime_id: &str,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.archive_session(session_id, cx);
            return;
        }
        self.archive_sessions_for_runtime(runtime_id, vec![session_id.as_str().to_string()], cx);
    }

    pub(in crate::app) fn archive_sessions_for_runtime(
        &mut self,
        runtime_id: &str,
        session_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.archive_sessions(session_ids, cx);
            return;
        }
        if self.sidebar_batch_runtime_matches(runtime_id) {
            self.exit_sidebar_batch_mode();
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(runtime_id) else {
            cx.notify();
            return;
        };
        let parsed = session_ids
            .iter()
            .filter_map(|id| VibexSessionId::parse(id).ok())
            .collect::<Vec<_>>();
        if parsed.is_empty() {
            cx.notify();
            return;
        }
        for id in &parsed {
            self.sidebar_mirrors.remove_session(runtime_id, id);
        }
        self.sidebar_store.invalidate_projection(runtime_id);
        self.clear_sidebar_context_menu_target(cx);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            for session_id in parsed {
                let _ = backend
                    .agent()
                    .archive_session(MutationRequest::new(session_id))
                    .await;
            }
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let _ = runner.await;
            },
        )
        .detach();
    }

    pub(in crate::app) fn confirm_delete_sessions_for_runtime(
        &mut self,
        runtime_id: String,
        session_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.confirm_delete_sessions(session_ids, window, cx);
            return;
        }
        let count = session_ids.len();
        if count == 0 {
            return;
        }
        let strings = self.strings();
        let locale = self.resolved_locale();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let runtime_id = runtime_id.clone();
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
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_sessions_for_runtime(&runtime_id, session_ids, cx);
                    });
                    true
                })
        });
    }

    pub(in crate::app) fn delete_sessions_for_runtime(
        &mut self,
        runtime_id: &str,
        session_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.delete_sessions(session_ids, cx);
            return;
        }
        if self.sidebar_batch_runtime_matches(runtime_id) {
            self.exit_sidebar_batch_mode();
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(runtime_id) else {
            cx.notify();
            return;
        };
        let parsed = session_ids
            .iter()
            .filter_map(|id| VibexSessionId::parse(id).ok())
            .collect::<Vec<_>>();
        if parsed.is_empty() {
            cx.notify();
            return;
        }
        for id in &parsed {
            self.sidebar_mirrors.remove_session(runtime_id, id);
        }
        self.sidebar_store.invalidate_projection(runtime_id);
        self.clear_sidebar_context_menu_target(cx);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            for session_id in parsed {
                let _ = backend
                    .agent()
                    .delete_session(MutationRequest::new(session_id))
                    .await;
            }
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let _ = runner.await;
            },
        )
        .detach();
    }

    pub(in crate::app) fn confirm_delete_session_for_runtime(
        &mut self,
        runtime_id: String,
        session_id: VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.confirm_delete_session(session_id, window, cx);
            return;
        }
        let title = self
            .sidebar_mirrors
            .get(&runtime_id)
            .and_then(|mirror| {
                mirror
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .map(|session| session.title.clone())
            })
            .unwrap_or_else(|| session_id.as_str().to_string());
        let strings = self.strings();
        let locale = self.resolved_locale();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let runtime_id = runtime_id.clone();
            let session_id = session_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(strings.sidebar_confirm_delete_session)
                .child(sidebar_delete_session_description(locale, &title))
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
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_session_for_runtime(&runtime_id, session_id.clone(), cx);
                    });
                    true
                })
        });
    }

    pub(in crate::app) fn delete_session_for_runtime(
        &mut self,
        runtime_id: &str,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.delete_session(session_id, cx);
            return;
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(runtime_id) else {
            return;
        };
        self.sidebar_mirrors.remove_session(runtime_id, &session_id);
        self.sidebar_store.invalidate_projection(runtime_id);
        self.clear_sidebar_context_menu_target(cx);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let _ = backend
                .agent()
                .delete_session(MutationRequest::new(session_id))
                .await;
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let _ = runner.await;
            },
        )
        .detach();
    }

    pub(in crate::app) fn confirm_delete_project_for_runtime(
        &mut self,
        runtime_id: String,
        project_id: ProjectId,
        project_label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.confirm_delete_project(project_id, project_label, window, cx);
            return;
        }
        let name = if !project_label.is_empty() {
            project_label
        } else {
            self.sidebar_mirrors
                .get(&runtime_id)
                .and_then(|mirror| {
                    mirror
                        .projects
                        .iter()
                        .find(|project| project.id == project_id)
                        .map(|project| project.name.clone())
                })
                .unwrap_or_else(|| project_id.as_str().to_string())
        };
        let strings = self.strings();
        let locale = self.resolved_locale();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let runtime_id = runtime_id.clone();
            let project_id = project_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(strings.sidebar_confirm_delete_project)
                .child(sidebar_delete_project_description(locale, &name))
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
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_project_for_runtime(&runtime_id, project_id.clone(), cx);
                    });
                    true
                })
        });
    }

    pub(in crate::app) fn delete_project_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: ProjectId,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == self.active_sidebar_runtime_id() {
            self.delete_project(project_id, cx);
            return;
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(runtime_id) else {
            return;
        };
        self.sidebar_mirrors.remove_project(runtime_id, &project_id);
        self.sidebar_store.invalidate_projection(runtime_id);
        self.clear_sidebar_context_menu_target(cx);
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let _ = backend
                .workspace()
                .delete_project(MutationRequest::new(project_id))
                .await;
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let _ = runner.await;
            },
        )
        .detach();
    }

    pub(in crate::app) fn apply_sidebar_organization_mutation_to_authority(
        &mut self,
        runtime_id: &str,
        authority: &str,
        mutation: &vibex_core::RemoteSidebarOrganizationMutation,
        folder_id: &str,
        group_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<
        (
            SidebarMutationOutcome,
            vibex_core::RemoteSidebarOrganizationSnapshot,
        ),
        SidebarMutationRejection,
    > {
        let showing_that_authority = self.ui_state.sidebar.active_authority() == authority;
        let mut view = self.sidebar_organization_view_for_runtime(runtime_id);
        let (session_projects, session_workspaces) = if showing_that_authority {
            (
                self.sidebar_session_projects(),
                self.sidebar_session_workspaces(),
            )
        } else if let Some(mirror) = self.sidebar_mirrors.get(runtime_id) {
            if matches!(
                mutation,
                vibex_core::RemoteSidebarOrganizationMutation::MoveItems { .. }
            ) {
                let ordered_project_ids = mirror
                    .projects
                    .iter()
                    .map(|project| project.id.as_str().to_string())
                    .collect::<Vec<_>>();
                let ordered_session_ids = mirror
                    .sessions
                    .iter()
                    .filter(|session| session.deleted_at_ms.is_none())
                    .map(|session| session.id.as_str().to_string())
                    .collect::<Vec<_>>();
                view.seed_missing_placements(&ordered_project_ids, &ordered_session_ids);
            }
            let session_projects = mirror
                .sessions
                .iter()
                .filter(|session| session.deleted_at_ms.is_none())
                .map(|session| {
                    (
                        session.id.as_str().to_string(),
                        session.project_id.as_str().to_string(),
                    )
                })
                .collect::<BTreeMap<_, _>>();
            let session_workspaces = mirror
                .sessions
                .iter()
                .filter(|session| session.deleted_at_ms.is_none())
                .map(|session| {
                    (
                        session.id.as_str().to_string(),
                        session.workspace_id.as_str().to_string(),
                    )
                })
                .collect::<BTreeMap<_, _>>();
            (session_projects, session_workspaces)
        } else {
            (BTreeMap::new(), BTreeMap::new())
        };

        let outcome = view.apply_remote(
            mutation,
            &session_projects,
            &session_workspaces,
            folder_id,
            group_id,
        )?;
        if let SidebarMutationOutcome::Applied(effect) = &outcome {
            let seeded_missing_parked = !showing_that_authority
                && !self
                    .ui_state
                    .sidebar
                    .authority_arrangements
                    .contains_key(authority);
            self.ui_state
                .sidebar
                .mutate_arrangement_for(authority, |arrangement| {
                    if seeded_missing_parked || effect.organization {
                        arrangement.organization = view.organization.clone();
                        arrangement.project_order = view.project_order.clone();
                        arrangement.session_order = view.session_order.clone();
                        arrangement.session_order_anchored_at_ms =
                            view.session_order_anchored_at_ms;
                    }
                    if seeded_missing_parked || effect.navigation {
                        arrangement.collapsed_project_ids = view.collapsed_project_ids.clone();
                        arrangement.collapsed_workspace_ids = view.collapsed_workspace_ids.clone();
                        arrangement.pinned_session_ids = view.pinned_session_ids.clone();
                        arrangement.workspace_order = view.workspace_order.clone();
                        arrangement.worktree_titles = view.worktree_titles.clone();
                        arrangement.project_location_preferences =
                            view.project_location_preferences.clone();
                        arrangement.project_appearances = view.project_appearances.clone();
                    }
                });
            if showing_that_authority {
                if effect.organization {
                    self.sidebar_state.row_order = self.ui_state.sidebar.session_order.clone();
                }
                if effect.navigation {
                    self.sidebar_state.collapsed_ids =
                        self.ui_state.sidebar.collapsed_project_ids.clone();
                    self.sidebar_state.pinned_ids =
                        self.ui_state.sidebar.pinned_session_ids.clone();
                    self.ui_state.session.auto_continue_session_overrides =
                        view.auto_continue_session_overrides.clone();
                    self.auto_continue_enabled_by_default = view.auto_continue_enabled_by_default;
                    self.ui_state.session.auto_continue_enabled_by_default =
                        view.auto_continue_enabled_by_default;
                    self.auto_continue_disabled_project_ids =
                        view.auto_continue_disabled_project_ids.clone();
                    self.ui_state.session.auto_continue_disabled_project_ids =
                        view.auto_continue_disabled_project_ids.clone();
                    self.auto_continue_session_ids = view.auto_continue_session_ids.clone();
                    self.auto_continue_paused_session_ids =
                        view.auto_continue_paused_session_ids.clone();
                    self.ui_state.session.auto_continue_paused_session_ids =
                        view.auto_continue_paused_session_ids.clone();
                }
            }
            if matches!(
                mutation,
                vibex_core::RemoteSidebarOrganizationMutation::SetHierarchyMode { .. }
            ) {
                self.ui_state.sidebar.hierarchy_mode = view.hierarchy_mode;
            }
            self.sidebar_store.invalidate_projection(runtime_id);
            self.queue_agent_ui_state();
        }
        let mut snapshot = if showing_that_authority {
            self.sidebar_organization_view_for(authority).to_remote()
        } else {
            view.to_remote()
        };
        snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
        snapshot.repo_hub_enabled = true;
        snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
        if matches!(outcome, SidebarMutationOutcome::Applied(_))
            && self
                .sidebar_mirrors
                .update_organization(runtime_id, snapshot.clone())
        {
            self.schedule_sidebar_mirror_flush(cx);
        }
        Ok((outcome, snapshot))
    }

    /// Unified runtime-targeted sidebar mutation entrypoint.
    ///
    /// Routes `LOCAL_RUNTIME_ID` directly to `LOCAL_AUTHORITY` persistence and
    /// embedded invalidation, while remote runtimes apply optimistically to
    /// their own arrangement + mirror and drain serially through their own
    /// `RuntimeSidebarStore` queue via `backend_facade_for_runtime(runtime_id)`
    /// without disturbing the focal center workbench.
    pub(in crate::app) fn enqueue_sidebar_mutation_for_runtime_with_ids(
        &mut self,
        runtime_id: &str,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        cx: &mut Context<Self>,
    ) -> Result<(String, String), SidebarMutationRejection> {
        if runtime_id != LOCAL_RUNTIME_ID
            && self
                .sidebar_mutation_backend_for_runtime(runtime_id)
                .is_none()
        {
            return Err(SidebarMutationRejection::Rejected);
        }
        let authority_key = self.sidebar_authority_for_runtime(runtime_id);
        let local_folder_id = RequestId::new().to_string();
        let local_group_id = RequestId::new().to_string();
        let (outcome, _snapshot) = self.apply_sidebar_organization_mutation_to_authority(
            runtime_id,
            &authority_key,
            &mutation,
            &local_folder_id,
            &local_group_id,
            cx,
        )?;
        if runtime_id == LOCAL_RUNTIME_ID {
            if matches!(outcome, SidebarMutationOutcome::Applied(_)) {
                self.publish_embedded_sidebar_invalidation();
                cx.notify();
            }
            return Ok((local_folder_id, local_group_id));
        }
        if !matches!(outcome, SidebarMutationOutcome::Applied(_)) {
            return Ok((local_folder_id, local_group_id));
        }
        let local_created_folder_id = matches!(
            mutation,
            vibex_core::RemoteSidebarOrganizationMutation::CreateFolder { .. }
        )
        .then(|| local_folder_id.clone());
        let local_created_group_id = matches!(
            mutation,
            vibex_core::RemoteSidebarOrganizationMutation::CreateGroup { .. }
        )
        .then(|| local_group_id.clone());
        self.sidebar_store.enqueue_mutation(
            runtime_id,
            PendingRemoteSidebarMutation {
                mutation,
                authority_key,
                local_created_folder_id,
                local_created_group_id,
                local_enqueued_message_id: None,
            },
        );
        self.drain_runtime_sidebar_mutations(runtime_id.to_string(), cx);
        cx.notify();
        Ok((local_folder_id, local_group_id))
    }

    pub(in crate::app) fn enqueue_sidebar_mutation_for_runtime(
        &mut self,
        runtime_id: &str,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        cx: &mut Context<Self>,
    ) -> Result<(), SidebarMutationRejection> {
        self.enqueue_sidebar_mutation_for_runtime_with_ids(runtime_id, mutation, cx)
            .map(|_| ())
    }

    pub(in crate::app) fn sync_focal_optimistic_organization_to_mirror(
        &mut self,
        runtime_id: &str,
    ) {
        let optimistic_snapshot = self.sidebar_organization_view().to_remote();
        self.sidebar_mirrors
            .update_organization(runtime_id, optimistic_snapshot);
    }

    pub(in crate::app) fn enqueue_remote_sidebar_mutation(
        &mut self,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
        self.sync_focal_optimistic_organization_to_mirror(&runtime_id);
        self.sidebar_store.enqueue_mutation(
            &runtime_id,
            PendingRemoteSidebarMutation {
                mutation,
                authority_key,
                local_created_folder_id: None,
                local_created_group_id: None,
                local_enqueued_message_id: None,
            },
        );
        self.drain_runtime_sidebar_mutations(runtime_id, cx);
    }

    pub(in crate::app) fn enqueue_remote_sidebar_mutation_with_created_folder(
        &mut self,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        local_folder_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
        self.sync_focal_optimistic_organization_to_mirror(&runtime_id);
        self.sidebar_store.enqueue_mutation(
            &runtime_id,
            PendingRemoteSidebarMutation {
                mutation,
                authority_key,
                local_created_folder_id: Some(local_folder_id),
                local_created_group_id: None,
                local_enqueued_message_id: None,
            },
        );
        self.drain_runtime_sidebar_mutations(runtime_id, cx);
    }

    pub(in crate::app) fn enqueue_remote_sidebar_mutation_with_created_group(
        &mut self,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        local_group_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
        self.sync_focal_optimistic_organization_to_mirror(&runtime_id);
        self.sidebar_store.enqueue_mutation(
            &runtime_id,
            PendingRemoteSidebarMutation {
                mutation,
                authority_key,
                local_created_folder_id: None,
                local_created_group_id: Some(local_group_id),
                local_enqueued_message_id: None,
            },
        );
        self.drain_runtime_sidebar_mutations(runtime_id, cx);
    }

    pub(in crate::app) fn sync_remote_group_membership(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return;
        };
        if let Some(members) = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
        {
            if let Some(pending_session_id) = self
                .pending_new_session
                .as_ref()
                .map(|pending| pending.session_id.clone())
                .filter(|pending_id| members.iter().any(|id| id == pending_id.as_str()))
            {
                let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
                self.sync_focal_optimistic_organization_to_mirror(&runtime_id);
                self.record_pending_remote_new_session_filing(
                    runtime_id,
                    authority_key,
                    pending_session_id,
                    None,
                    Some(group_id.to_string()),
                );
                return;
            }
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers {
                    group_id: group_id.to_string(),
                    session_ids: members,
                },
                cx,
            );
        } else {
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup {
                    group_id: group_id.to_string(),
                },
                cx,
            );
        }
    }

    pub(in crate::app) fn record_pending_remote_new_session_filing(
        &mut self,
        runtime_id: String,
        authority_key: String,
        session_id: VibexSessionId,
        folder_id: Option<String>,
        group_id: Option<String>,
    ) {
        if let Some(existing) = self
            .pending_remote_new_session_filings
            .iter_mut()
            .find(|entry| {
                entry.runtime_id == runtime_id
                    && entry.authority_key == authority_key
                    && entry.session_id == session_id
            })
        {
            if folder_id.is_some() {
                existing.folder_id = folder_id;
            }
            if group_id.is_some() {
                existing.group_id = group_id;
            }
            return;
        }
        self.pending_remote_new_session_filings
            .push(PendingRemoteNewSessionFiling {
                runtime_id,
                authority_key,
                session_id,
                folder_id,
                group_id,
            });
    }

    pub(in crate::app) fn reapply_pending_remote_new_session_filings(
        &mut self,
        runtime_id: &str,
    ) -> bool {
        let pending = self
            .pending_remote_new_session_filings
            .iter()
            .filter(|entry| entry.runtime_id == runtime_id)
            .cloned()
            .collect::<Vec<_>>();
        if pending.is_empty() {
            return false;
        }
        let session_projects = self.sidebar_session_projects();
        let session_workspaces = self.sidebar_session_workspaces();
        let mut applied = false;
        for entry in pending {
            if let Some(folder_id) = entry.folder_id.as_deref()
                && let Some(session_workspace_id) = self
                    .registered_session(entry.session_id.as_str())
                    .map(|session| session.workspace_id.as_str().to_string())
                && self
                    .ui_state
                    .sidebar
                    .organization
                    .folder(folder_id)
                    .is_some_and(|folder| {
                        folder
                            .workspace_id
                            .as_deref()
                            .is_none_or(|workspace_id| workspace_id == session_workspace_id)
                    })
                && self.ui_state.sidebar.organization.place_into_folder(
                    &SidebarOrganizationItem::Session(entry.session_id.as_str().to_string()),
                    folder_id,
                    &session_projects,
                )
            {
                self.ui_state
                    .sidebar
                    .organization
                    .collapsed_folder_ids
                    .remove(folder_id);
                applied = true;
            }
            if let Some(group_id) = entry.group_id.as_deref()
                && self.ui_state.sidebar.organization.add_sessions_to_group(
                    group_id,
                    std::slice::from_ref(&entry.session_id.as_str().to_string()),
                    &session_workspaces,
                )
            {
                self.ui_state
                    .sidebar
                    .organization
                    .collapsed_group_ids
                    .remove(group_id);
                applied = true;
            }
        }
        applied
    }

    pub(in crate::app) fn flush_pending_remote_new_session_filings(
        &mut self,
        pending_session_id: &VibexSessionId,
        confirmed_session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            self.pending_remote_new_session_filings.retain(|entry| {
                entry.session_id != *pending_session_id && entry.session_id != *confirmed_session_id
            });
            return;
        };
        let mut ready = Vec::new();
        let mut remaining = Vec::new();
        for entry in std::mem::take(&mut self.pending_remote_new_session_filings) {
            if entry.runtime_id == runtime_id
                && (entry.session_id == *pending_session_id
                    || entry.session_id == *confirmed_session_id)
            {
                ready.push(entry);
            } else {
                remaining.push(entry);
            }
        }
        self.pending_remote_new_session_filings = remaining;
        if ready.is_empty() {
            return;
        }
        let authority_key = self.sidebar_authority_for_runtime(&runtime_id);
        let session_workspace_id = self
            .registered_session(confirmed_session_id.as_str())
            .map(|session| session.workspace_id.as_str().to_string());
        let session_projects = self.sidebar_session_projects();
        let session_workspaces = self.sidebar_session_workspaces();
        let mut enqueued_folder_move = false;
        let mut changed_groups = BTreeSet::new();
        for entry in ready {
            if let Some(folder_id) = entry.folder_id
                && let Some(workspace_id) = session_workspace_id.as_deref()
                && self
                    .ui_state
                    .sidebar
                    .organization
                    .folder(&folder_id)
                    .is_some_and(|folder| {
                        folder
                            .workspace_id
                            .as_deref()
                            .is_none_or(|folder_ws| folder_ws == workspace_id)
                    })
                && self.ui_state.sidebar.organization.place_into_folder(
                    &SidebarOrganizationItem::Session(confirmed_session_id.as_str().to_string()),
                    &folder_id,
                    &session_projects,
                )
            {
                self.ui_state
                    .sidebar
                    .organization
                    .collapsed_folder_ids
                    .remove(&folder_id);
                self.sidebar_store.enqueue_mutation(
                    &runtime_id,
                    PendingRemoteSidebarMutation {
                        mutation: vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                            items: vec![vibex_core::RemoteSidebarItemRef {
                                kind: vibex_core::RemoteSidebarItemKind::Session,
                                id: confirmed_session_id.as_str().to_string(),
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
                        mutation:
                            vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed {
                                folder_id,
                                collapsed: false,
                            },
                        authority_key: authority_key.clone(),
                        local_created_folder_id: None,
                        local_created_group_id: None,
                        local_enqueued_message_id: None,
                    },
                );
                enqueued_folder_move = true;
            }
            if let Some(group_id) = entry.group_id
                && self
                    .ui_state
                    .sidebar
                    .organization
                    .group(&group_id)
                    .is_some()
                && self.ui_state.sidebar.organization.add_sessions_to_group(
                    &group_id,
                    std::slice::from_ref(&confirmed_session_id.as_str().to_string()),
                    &session_workspaces,
                )
            {
                self.ui_state
                    .sidebar
                    .organization
                    .collapsed_group_ids
                    .remove(&group_id);
                changed_groups.insert(group_id);
            }
        }
        if enqueued_folder_move || !changed_groups.is_empty() {
            if !changed_groups.is_empty() {
                self.sync_user_session_groups(&changed_groups);
            }
            self.queue_ui_state();
            self.sync_focal_optimistic_organization_to_mirror(&runtime_id);
            for group_id in changed_groups {
                self.sync_remote_group_membership(&group_id, cx);
            }
            if enqueued_folder_move {
                self.drain_remote_sidebar_mutations(cx);
            }
        }
    }

    pub(in crate::app) fn drain_remote_sidebar_mutations(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime_id) = self.active_remote_runtime_id() {
            self.drain_runtime_sidebar_mutations(runtime_id, cx);
        }
    }

    pub(in crate::app) fn drain_runtime_sidebar_mutations(
        &mut self,
        runtime_id: String,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == LOCAL_RUNTIME_ID {
            self.sidebar_store.clear_pending_mutations(&runtime_id);
            self.sidebar_store.set_mutation_task(&runtime_id, None);
            return;
        }
        if self.sidebar_store.mutation_task_active(&runtime_id) {
            return;
        }
        let Some(pending) = self.sidebar_store.pop_next_mutation(&runtime_id) else {
            return;
        };
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(&runtime_id) else {
            self.sidebar_store.clear_pending_mutations(&runtime_id);
            return;
        };
        let generation = self.sidebar_store.sync_generation(&runtime_id);
        let authority = pending.authority_key.clone();
        let known_folder_ids = pending
            .local_created_folder_id
            .as_deref()
            .map(|local_id| {
                self.ui_state
                    .sidebar
                    .arrangement_for(&authority)
                    .organization
                    .folders
                    .keys()
                    .filter(|id| id.as_str() != local_id)
                    .cloned()
                    .collect::<BTreeSet<_>>()
            })
            .unwrap_or_default();
        let is_bot_group_create = matches!(
            &pending.mutation,
            vibex_core::RemoteSidebarOrganizationMutation::CreateBotGroup { .. }
        );
        let known_group_ids = if !is_bot_group_create {
            pending
                .local_created_group_id
                .as_deref()
                .map(|local_id| {
                    self.ui_state
                        .sidebar
                        .arrangement_for(&authority)
                        .organization
                        .groups
                        .keys()
                        .filter(|id| id.as_str() != local_id)
                        .cloned()
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default()
        } else {
            BTreeSet::new()
        };
        let known_bot_group_ids = if is_bot_group_create {
            pending
                .local_created_group_id
                .as_deref()
                .map(|local_id| {
                    self.ui_state
                        .bot_sidebar
                        .state_for(&authority)
                        .groups
                        .into_iter()
                        .map(|group| group.id)
                        .filter(|id| id.as_str() != local_id)
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default()
        } else {
            BTreeSet::new()
        };
        let known_queued_message_ids = if pending.local_enqueued_message_id.is_some() {
            if self.active_remote_runtime_id().as_deref() == Some(runtime_id.as_str())
                && self.ui_state.sidebar.active_authority() == authority
            {
                self.composer_queue_synced_remote_message_ids.clone()
            } else {
                self.parked_composer_queues
                    .get(&authority)
                    .map(|parked| parked.synced_remote_message_ids.clone())
                    .unwrap_or_default()
            }
        } else {
            BTreeSet::new()
        };
        let enqueued_match = match &pending.mutation {
            vibex_core::RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                session_id,
                text,
                ..
            } => Some((session_id.clone(), text.clone(), None)),
            vibex_core::RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                session_id,
                text,
                scheduled_at_ms,
                ..
            } => Some((session_id.clone(), text.clone(), Some(*scheduled_at_ms))),
            _ => None,
        };
        let is_queue_mutation = remote_sidebar_mutation_is_queue_mutation(&pending.mutation);
        let is_bot_sidebar_mutation =
            remote_sidebar_mutation_is_bot_sidebar_mutation(&pending.mutation);
        let is_unread_mutation = matches!(
            &pending.mutation,
            vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread { .. }
        );
        let mutation = pending.mutation;
        let local_created_folder_id = pending.local_created_folder_id;
        let local_created_group_id = pending.local_created_group_id;
        let local_enqueued_message_id = pending.local_enqueued_message_id;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .sidebar()
                .mutate_sidebar_organization(mutation, None)
                .await
        });
        let task_runtime_id = runtime_id.clone();
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.sidebar_store.sync_generation(&task_runtime_id) != generation {
                        return;
                    }
                    this.sidebar_store.set_mutation_task(&task_runtime_id, None);
                    let is_focal = this.active_remote_runtime_id().as_deref()
                        == Some(task_runtime_id.as_str())
                        && this.ui_state.sidebar.active_authority() == authority;
                    match outcome {
                        Ok(Ok(snapshot)) => {
                            if let Some(local_id) = local_created_folder_id.as_deref()
                                && let Some(server_id) = snapshot
                                    .folders
                                    .iter()
                                    .find(|folder| !known_folder_ids.contains(&folder.id))
                                    .map(|folder| folder.id.clone())
                                && server_id != local_id
                            {
                                let mut remapped = false;
                                this.ui_state.sidebar.mutate_arrangement_for(
                                    &authority,
                                    |arrangement| {
                                        remapped = arrangement
                                            .organization
                                            .remap_folder_id(local_id, &server_id);
                                    },
                                );
                                if remapped {
                                    this.sidebar_store.invalidate_projection(&task_runtime_id);
                                    let updated_snapshot =
                                        this.sidebar_organization_view_for(&authority).to_remote();
                                    this.sidebar_mirrors
                                        .update_organization(&task_runtime_id, updated_snapshot);
                                }
                                if this.sidebar_rename_runtime_matches(&task_runtime_id)
                                    && matches!(
                                        &this.sidebar_rename_target,
                                        Some(SidebarRenameTarget::Folder(id)) if id == local_id
                                    )
                                {
                                    this.sidebar_rename_target =
                                        Some(SidebarRenameTarget::Folder(server_id.clone()));
                                }
                                if is_focal {
                                    if this.new_session_folder_id.as_deref() == Some(local_id) {
                                        this.new_session_folder_id = Some(server_id.clone());
                                    }
                                    if this.pending_new_session_folder_setup.as_deref()
                                        == Some(local_id)
                                    {
                                        this.pending_new_session_folder_setup =
                                            Some(server_id.clone());
                                    }
                                    for filing in &mut this.pending_remote_new_session_filings {
                                        if filing.runtime_id == task_runtime_id
                                            && filing.folder_id.as_deref() == Some(local_id)
                                        {
                                            filing.folder_id = Some(server_id.clone());
                                        }
                                    }
                                    let local_item =
                                        SidebarOrganizationItem::Folder(local_id.to_string());
                                    let server_item =
                                        SidebarOrganizationItem::Folder(server_id.clone());
                                    if this.sidebar_move_selected_items.remove(&local_item) {
                                        this.sidebar_move_selected_items
                                            .insert(server_item.clone());
                                    }
                                    if this.sidebar_move_selection_anchor.as_ref()
                                        == Some(&local_item)
                                    {
                                        this.sidebar_move_selection_anchor = Some(server_item);
                                    }
                                }
                                this.sidebar_store.for_each_pending_mutation_mut(
                                    &task_runtime_id,
                                    |queued| {
                                        remap_remote_sidebar_folder_id(
                                            &mut queued.mutation,
                                            local_id,
                                            &server_id,
                                        );
                                    },
                                );
                            }
                            if is_bot_group_create
                                && let Some(local_id) = local_created_group_id.as_deref()
                                && let Some(server_id) = snapshot
                                    .bot_custom_groups
                                    .iter()
                                    .find(|group| !known_bot_group_ids.contains(&group.id))
                                    .map(|group| group.id.clone())
                                && server_id != local_id
                            {
                                this.ui_state
                                    .bot_sidebar
                                    .mutate_state_for(&authority, |bot_state| {
                                        for group in &mut bot_state.groups {
                                            if group.id == local_id {
                                                group.id = server_id.clone();
                                            }
                                        }
                                        for assigned in bot_state.bot_group_assignments.values_mut()
                                        {
                                            if assigned == local_id {
                                                *assigned = server_id.clone();
                                            }
                                        }
                                    });
                                this.sidebar_store.for_each_pending_mutation_mut(
                                    &task_runtime_id,
                                    |queued| {
                                        remap_remote_sidebar_bot_group_id(
                                            &mut queued.mutation,
                                            local_id,
                                            &server_id,
                                        );
                                    },
                                );
                            }
                            if !is_bot_group_create
                                && let Some(local_id) = local_created_group_id.as_deref()
                                && let Some(server_id) = snapshot
                                    .groups
                                    .iter()
                                    .find(|group| !known_group_ids.contains(&group.id))
                                    .map(|group| group.id.clone())
                                && server_id != local_id
                            {
                                let mut remapped = false;
                                this.ui_state.sidebar.mutate_arrangement_for(
                                    &authority,
                                    |arrangement| {
                                        remapped = arrangement
                                            .organization
                                            .remap_group_id(local_id, &server_id);
                                    },
                                );
                                if remapped {
                                    this.sidebar_store.invalidate_projection(&task_runtime_id);
                                    let updated_snapshot =
                                        this.sidebar_organization_view_for(&authority).to_remote();
                                    this.sidebar_mirrors
                                        .update_organization(&task_runtime_id, updated_snapshot);
                                }
                                if this.sidebar_rename_runtime_matches(&task_runtime_id)
                                    && matches!(
                                        &this.sidebar_rename_target,
                                        Some(SidebarRenameTarget::Group(id)) if id == local_id
                                    )
                                {
                                    this.sidebar_rename_target =
                                        Some(SidebarRenameTarget::Group(server_id.clone()));
                                }
                                if is_focal {
                                    if this.new_session_group_id.as_deref() == Some(local_id) {
                                        this.new_session_group_id = Some(server_id.clone());
                                    }
                                    if this.pending_new_session_group_setup.as_deref()
                                        == Some(local_id)
                                    {
                                        this.pending_new_session_group_setup =
                                            Some(server_id.clone());
                                    }
                                    for filing in &mut this.pending_remote_new_session_filings {
                                        if filing.runtime_id == task_runtime_id
                                            && filing.group_id.as_deref() == Some(local_id)
                                        {
                                            filing.group_id = Some(server_id.clone());
                                        }
                                    }
                                    if matches!(
                                        &this.new_session_pane_target,
                                        Some((PaneHostKey::Group(id), _)) if id == local_id
                                    ) && let Some((_, pane_id)) =
                                        this.new_session_pane_target.take()
                                    {
                                        this.new_session_pane_target = Some((
                                            PaneHostKey::Group(server_id.clone()),
                                            pane_id,
                                        ));
                                    }
                                    let local_item =
                                        SidebarOrganizationItem::Group(local_id.to_string());
                                    let server_item =
                                        SidebarOrganizationItem::Group(server_id.clone());
                                    if this.sidebar_move_selected_items.remove(&local_item) {
                                        this.sidebar_move_selected_items
                                            .insert(server_item.clone());
                                    }
                                    if this.sidebar_move_selection_anchor.as_ref()
                                        == Some(&local_item)
                                    {
                                        this.sidebar_move_selection_anchor = Some(server_item);
                                    }
                                }
                                this.sidebar_store.for_each_pending_mutation_mut(
                                    &task_runtime_id,
                                    |queued| {
                                        remap_remote_sidebar_group_id(
                                            &mut queued.mutation,
                                            local_id,
                                            &server_id,
                                        );
                                    },
                                );
                            }
                            if let Some(local_id) = local_enqueued_message_id
                                && let Some((target_session_id, target_text, target_schedule)) =
                                    enqueued_match.as_ref()
                            {
                                let server_id = snapshot
                                    .queued_sends
                                    .iter()
                                    .rev()
                                    .find(|entry| {
                                        !known_queued_message_ids.contains(&entry.message_id)
                                            && entry.session_id == *target_session_id
                                            && entry.text == *target_text
                                            && entry.scheduled_at_ms == *target_schedule
                                    })
                                    .or_else(|| {
                                        snapshot.queued_sends.iter().rev().find(|entry| {
                                            !known_queued_message_ids.contains(&entry.message_id)
                                                && entry.session_id == *target_session_id
                                        })
                                    })
                                    .map(|entry| entry.message_id);
                                if let Some(server_id) = server_id {
                                    if is_focal {
                                        if server_id != local_id {
                                            this.remap_local_composer_queue_message_id(
                                                local_id, server_id,
                                            );
                                        }
                                        this.composer_queue_synced_remote_message_ids
                                            .insert(server_id);
                                    } else if let Some(parked) =
                                        this.parked_composer_queues.get_mut(&authority)
                                    {
                                        if server_id != local_id {
                                            for message in &mut parked.queue {
                                                if message.id == local_id {
                                                    message.id = server_id;
                                                }
                                            }
                                            parked.serial = parked.serial.max(server_id);
                                            this.sidebar_store.for_each_pending_mutation_mut(
                                                &task_runtime_id,
                                                |queued| {
                                                    if queued.local_enqueued_message_id
                                                        == Some(local_id)
                                                    {
                                                        queued.local_enqueued_message_id =
                                                            Some(server_id);
                                                    }
                                                    remap_remote_sidebar_queued_message_id(
                                                        &mut queued.mutation,
                                                        local_id,
                                                        server_id,
                                                    );
                                                },
                                            );
                                        }
                                        parked.synced_remote_message_ids.insert(server_id);
                                    }
                                }
                            }
                            if !this.sidebar_store.has_pending_mutations(&task_runtime_id) {
                                if is_focal {
                                    this.apply_remote_sidebar_organization_snapshot(&snapshot);
                                    this.sync_remote_composer_queue_edit_holds(cx);
                                    if !is_unread_mutation {
                                        this.acknowledge_remote_actively_viewed_unread(
                                            &snapshot,
                                            cx,
                                        );
                                    }
                                    this.reconcile_sidebar_state();
                                    this.schedule_composer_queue_flush(cx);
                                } else {
                                    this.apply_parked_remote_sidebar_organization_snapshot(
                                        &task_runtime_id,
                                        &authority,
                                        &snapshot,
                                    );
                                }
                                this.schedule_sidebar_mirror_flush(cx);
                                if !this
                                    .sidebar_store
                                    .has_in_flight_mutations(&task_runtime_id)
                                    && this
                                        .sidebar_store
                                        .take_deferred_snapshot_refresh(&task_runtime_id)
                                {
                                    this.refresh_runtime_sidebar_organization_snapshot(
                                        task_runtime_id,
                                        authority,
                                        cx,
                                    );
                                }
                                cx.notify();
                            } else {
                                this.sidebar_store.set_organization_revision(
                                    &task_runtime_id,
                                    Some(snapshot.revision),
                                );
                                this.drain_runtime_sidebar_mutations(task_runtime_id, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                runtime_id = %task_runtime_id,
                                error_code = %error.code,
                                error_message = %error.message,
                                "Remote sidebar organization mutation failed"
                            );
                            if is_unread_mutation {
                                this.sidebar_store.retain_pending_mutations(
                                    &task_runtime_id,
                                    |queued| {
                                        !matches!(
                                            queued.mutation,
                                            vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread { .. }
                                        )
                                    },
                                );
                                if this.sidebar_store.has_pending_mutations(&task_runtime_id) {
                                    this.drain_runtime_sidebar_mutations(task_runtime_id, cx);
                                }
                            } else if is_bot_sidebar_mutation
                                && matches!(
                                    error.code.as_str(),
                                    "unsupported_mutation"
                                        | "invalid_request"
                                        | "method_not_found"
                                        | "remote_sidebar_organization_shell_unavailable"
                                )
                            {
                                this.sidebar_store.retain_pending_mutations(
                                    &task_runtime_id,
                                    |queued| {
                                        !remote_sidebar_mutation_is_bot_sidebar_mutation(
                                            &queued.mutation,
                                        )
                                    },
                                );
                                if this.sidebar_store.has_pending_mutations(&task_runtime_id) {
                                    this.drain_runtime_sidebar_mutations(task_runtime_id, cx);
                                }
                            } else if error.code == "remote_sidebar_organization_shell_unavailable" {
                                this.sidebar_store
                                    .set_queue_sync_disabled(&task_runtime_id, true);
                                this.sidebar_store.clear_pending_mutations(&task_runtime_id);
                                if !is_queue_mutation {
                                    this.agent_error =
                                        Some(format!("{}: {}", error.code, error.message));
                                    this.refresh_runtime_sidebar_organization_snapshot(
                                        task_runtime_id,
                                        authority,
                                        cx,
                                    );
                                    cx.notify();
                                }
                            } else if is_queue_mutation
                                && matches!(
                                    error.code.as_str(),
                                    "unsupported_mutation" | "invalid_request" | "method_not_found"
                                )
                            {
                                this.sidebar_store
                                    .set_queue_sync_disabled(&task_runtime_id, true);
                                this.sidebar_store.retain_pending_mutations(
                                    &task_runtime_id,
                                    |queued| {
                                        !remote_sidebar_mutation_is_queue_mutation(&queued.mutation)
                                    },
                                );
                                if this.sidebar_store.has_pending_mutations(&task_runtime_id) {
                                    this.drain_runtime_sidebar_mutations(task_runtime_id, cx);
                                }
                            } else {
                                this.sidebar_store.clear_pending_mutations(&task_runtime_id);
                                if is_focal || !is_queue_mutation {
                                    this.agent_error =
                                        Some(format!("{}: {}", error.code, error.message));
                                }
                                this.refresh_runtime_sidebar_organization_snapshot(
                                    task_runtime_id,
                                    authority,
                                    cx,
                                );
                                cx.notify();
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                runtime_id = %task_runtime_id,
                                error = %error,
                                "Remote sidebar organization mutation task failed"
                            );
                            if is_unread_mutation {
                                if this.sidebar_store.has_pending_mutations(&task_runtime_id) {
                                    this.drain_runtime_sidebar_mutations(task_runtime_id, cx);
                                }
                            } else {
                                this.sidebar_store.clear_pending_mutations(&task_runtime_id);
                                if is_focal || !is_queue_mutation {
                                    this.agent_error =
                                        Some(format!("Remote sidebar sync failed: {error}"));
                                }
                                this.refresh_runtime_sidebar_organization_snapshot(
                                    task_runtime_id,
                                    authority,
                                    cx,
                                );
                                cx.notify();
                            }
                        }
                    }
                });
            },
        );
        self.sidebar_store
            .set_mutation_task(&runtime_id, Some(task));
    }

    pub(in crate::app) fn refresh_runtime_sidebar_organization_snapshot(
        &mut self,
        runtime_id: String,
        authority: String,
        cx: &mut Context<Self>,
    ) {
        if runtime_id == LOCAL_RUNTIME_ID || self.sidebar_store.mutation_task_active(&runtime_id) {
            return;
        }
        let Some(backend) = self.sidebar_mutation_backend_for_runtime(&runtime_id) else {
            return;
        };
        let generation = self.sidebar_store.sync_generation(&runtime_id);
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.sidebar().sidebar_organization().await },
            );
        let task_runtime_id = runtime_id.clone();
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.sidebar_store.sync_generation(&task_runtime_id) != generation {
                        return;
                    }
                    this.sidebar_store.set_mutation_task(&task_runtime_id, None);
                    let is_focal = this.active_remote_runtime_id().as_deref()
                        == Some(task_runtime_id.as_str())
                        && this.ui_state.sidebar.active_authority() == authority;
                    if this.sidebar_store.has_pending_mutations(&task_runtime_id) {
                        this.drain_runtime_sidebar_mutations(task_runtime_id, cx);
                    } else if let Ok(Ok(snapshot)) = outcome {
                        if is_focal {
                            this.apply_remote_sidebar_organization_snapshot(&snapshot);
                            this.sync_remote_composer_queue_edit_holds(cx);
                            this.acknowledge_remote_actively_viewed_unread(&snapshot, cx);
                            this.reconcile_sidebar_state();
                        } else {
                            this.apply_parked_remote_sidebar_organization_snapshot(
                                &task_runtime_id,
                                &authority,
                                &snapshot,
                            );
                        }
                        this.schedule_sidebar_mirror_flush(cx);
                        cx.notify();
                    }
                });
            },
        );
        self.sidebar_store
            .set_mutation_task(&runtime_id, Some(task));
    }

    pub(in crate::app) fn serve_sidebar_organization(
        &mut self,
        request: SidebarOrganizationRequest,
        cx: &mut Context<Self>,
    ) {
        // The bridge belongs to the embedded runtime, so its callers are
        // always talking about the embedded authority's arrangement.
        let authority = SidebarUiState::LOCAL_AUTHORITY;
        let showing_that_authority = self.ui_state.sidebar.active_authority() == authority;
        match request {
            SidebarOrganizationRequest::Snapshot { .. } => {
                let mut snapshot = self.sidebar_organization_view_for(authority).to_remote();
                snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
                snapshot.repo_hub_enabled = true;
                snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
                request.respond(Ok(snapshot));
            }
            SidebarOrganizationRequest::Mutate {
                ref mutation,
                expected_revision,
                ..
            } if !showing_that_authority => {
                let mutation = mutation.as_ref().clone();
                if !remote_sidebar_mutation_allows_parked_authority(&mutation) {
                    request.respond(Err(vibex_core::VibexError::capability(
                        "remote_sidebar_organization_authority_not_displayed",
                        "the desktop is driving another runtime, so live shell actions are unavailable right now",
                    )));
                    return;
                }
                let local_mirror = self.sidebar_mirrors.get(LOCAL_RUNTIME_ID);
                if remote_sidebar_mutation_requires_session_catalog(&mutation)
                    && local_mirror.is_none()
                {
                    request.respond(Err(vibex_core::VibexError::capability(
                        "remote_sidebar_organization_authority_not_displayed",
                        "the embedded sidebar catalog is not ready while driving another runtime",
                    )));
                    return;
                }
                let mut view = self.sidebar_organization_view_for(authority);
                if expected_revision.is_some_and(|revision| revision != view.revision) {
                    request.respond(Err(sidebar_mutation_error(
                        SidebarMutationRejection::StaleRevision,
                    )));
                    return;
                }
                let (session_projects, session_workspaces) = if let Some(mirror) = local_mirror {
                    if matches!(
                        mutation,
                        vibex_core::RemoteSidebarOrganizationMutation::MoveItems { .. }
                    ) {
                        let ordered_project_ids = mirror
                            .projects
                            .iter()
                            .map(|project| project.id.as_str().to_string())
                            .collect::<Vec<_>>();
                        let ordered_session_ids = mirror
                            .sessions
                            .iter()
                            .filter(|session| session.deleted_at_ms.is_none())
                            .map(|session| session.id.as_str().to_string())
                            .collect::<Vec<_>>();
                        view.seed_missing_placements(&ordered_project_ids, &ordered_session_ids);
                    }
                    let session_projects = mirror
                        .sessions
                        .iter()
                        .filter(|session| session.deleted_at_ms.is_none())
                        .map(|session| {
                            (
                                session.id.as_str().to_string(),
                                session.project_id.as_str().to_string(),
                            )
                        })
                        .collect::<BTreeMap<_, _>>();
                    let session_workspaces = mirror
                        .sessions
                        .iter()
                        .filter(|session| session.deleted_at_ms.is_none())
                        .map(|session| {
                            (
                                session.id.as_str().to_string(),
                                session.workspace_id.as_str().to_string(),
                            )
                        })
                        .collect::<BTreeMap<_, _>>();
                    (session_projects, session_workspaces)
                } else {
                    (BTreeMap::new(), BTreeMap::new())
                };
                let folder_id = RequestId::new().to_string();
                let group_id = RequestId::new().to_string();
                match view.apply_remote(
                    &mutation,
                    &session_projects,
                    &session_workspaces,
                    &folder_id,
                    &group_id,
                ) {
                    Ok(SidebarMutationOutcome::Applied(effect)) => {
                        self.ui_state
                            .sidebar
                            .mutate_arrangement_for(authority, |arrangement| {
                                if effect.organization {
                                    arrangement.organization = view.organization.clone();
                                    arrangement.project_order = view.project_order.clone();
                                    arrangement.session_order = view.session_order.clone();
                                    arrangement.session_order_anchored_at_ms =
                                        view.session_order_anchored_at_ms;
                                }
                                if effect.navigation {
                                    arrangement.collapsed_project_ids =
                                        view.collapsed_project_ids.clone();
                                    arrangement.collapsed_workspace_ids =
                                        view.collapsed_workspace_ids.clone();
                                    arrangement.pinned_session_ids =
                                        view.pinned_session_ids.clone();
                                    arrangement.workspace_order = view.workspace_order.clone();
                                    arrangement.worktree_titles = view.worktree_titles.clone();
                                    arrangement.project_location_preferences =
                                        view.project_location_preferences.clone();
                                    arrangement.project_appearances =
                                        view.project_appearances.clone();
                                }
                            });
                        if effect.unread
                            && let vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread {
                                session_ids,
                                unread,
                            } = &mutation
                        {
                            let parked = self
                                .parked_unread_states
                                .entry(authority.to_string())
                                .or_default();
                            for session_id in session_ids {
                                if *unread {
                                    parked.session_ids.insert(session_id.clone());
                                    parked.message_counts.entry(session_id.clone()).or_insert(1);
                                } else {
                                    parked.session_ids.remove(session_id);
                                    parked.message_counts.remove(session_id);
                                }
                            }
                            if parked.is_empty() {
                                self.parked_unread_states.remove(authority);
                            }
                        }
                        if matches!(
                            mutation,
                            vibex_core::RemoteSidebarOrganizationMutation::SetHierarchyMode { .. }
                        ) {
                            self.ui_state.sidebar.hierarchy_mode = view.hierarchy_mode;
                        }
                        if matches!(
                            mutation,
                            vibex_core::RemoteSidebarOrganizationMutation::SetBotPinned { .. }
                        ) {
                            let pinned_keys = view.bot_pinned_keys.clone();
                            self.ui_state
                                .bot_sidebar
                                .mutate_state_for(authority, |bot_state| {
                                    bot_state.pinned_keys = pinned_keys;
                                });
                        }
                        if matches!(
                            mutation,
                            vibex_core::RemoteSidebarOrganizationMutation::CreateBotGroup { .. }
                                | vibex_core::RemoteSidebarOrganizationMutation::RenameBotGroup { .. }
                                | vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup { .. }
                                | vibex_core::RemoteSidebarOrganizationMutation::SetBotGroupCollapsed { .. }
                                | vibex_core::RemoteSidebarOrganizationMutation::MoveBotGroup { .. }
                                | vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup { .. }
                        ) {
                            let groups = view.bot_custom_groups.clone();
                            let assignments = view.bot_group_assignments.clone();
                            self.ui_state
                                .bot_sidebar
                                .mutate_state_for(authority, |bot_state| {
                                    bot_state.groups = groups;
                                    bot_state.bot_group_assignments = assignments;
                                });
                        }
                        if matches!(
                            mutation,
                            vibex_core::RemoteSidebarOrganizationMutation::SetBotTag { .. }
                        ) {
                            let bot_tags = view.bot_tags.clone();
                            self.ui_state
                                .bot_sidebar
                                .mutate_state_for(authority, |bot_state| {
                                    bot_state.bot_tags = bot_tags;
                                });
                        }
                        if effect.organization || effect.navigation {
                            self.queue_ui_state();
                        }
                        let mut snapshot =
                            self.sidebar_organization_view_for(authority).to_remote();
                        snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
                        snapshot.repo_hub_enabled = true;
                        snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
                        if self
                            .sidebar_mirrors
                            .update_organization(LOCAL_RUNTIME_ID, snapshot.clone())
                        {
                            self.schedule_sidebar_mirror_flush(cx);
                        }
                        self.sidebar_store.invalidate_projection(LOCAL_RUNTIME_ID);
                        self.publish_embedded_sidebar_invalidation();
                        cx.notify();
                        request.respond(Ok(snapshot));
                    }
                    Ok(SidebarMutationOutcome::AlreadyApplied) => {
                        let mut snapshot =
                            self.sidebar_organization_view_for(authority).to_remote();
                        snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
                        snapshot.repo_hub_enabled = true;
                        snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
                        request.respond(Ok(snapshot));
                    }
                    Err(rejection) => request.respond(Err(sidebar_mutation_error(rejection))),
                }
            }
            SidebarOrganizationRequest::Mutate {
                ref mutation,
                expected_revision,
                ..
            } => {
                let mut mutation = mutation.as_ref().clone();
                if let Some(home_dir) = self.config.as_ref().map(|config| config.home_dir.as_path())
                {
                    vibex_desktop_runtime::materialize_sidebar_mutation_data_image_attachments(
                        home_dir,
                        &mut mutation,
                    );
                }
                let mut view = self.sidebar_organization_view_for(authority);
                if expected_revision.is_some_and(|revision| revision != view.revision) {
                    request.respond(Err(sidebar_mutation_error(
                        SidebarMutationRejection::StaleRevision,
                    )));
                    return;
                }
                let previous_groups = view.organization.groups.clone();
                // Work a queue mutation needs a window for, collected while the
                // mutation is applied and run after this update returns.
                let mut deferred_queue_work: Vec<QueueWorkDeferred> = Vec::new();
                let session_projects = self.sidebar_session_projects();
                let session_workspaces = self.sidebar_session_workspaces();
                let folder_id = RequestId::new().to_string();
                let group_id = RequestId::new().to_string();
                match view.apply_remote(
                    &mutation,
                    &session_projects,
                    &session_workspaces,
                    &folder_id,
                    &group_id,
                ) {
                    Ok(SidebarMutationOutcome::Applied(effect)) => {
                        if effect.organization {
                            self.ui_state.sidebar.organization = view.organization.clone();
                            self.ui_state.sidebar.project_order = view.project_order.clone();
                            self.ui_state.sidebar.session_order = view.session_order.clone();
                            self.ui_state.sidebar.session_order_anchored_at_ms =
                                view.session_order_anchored_at_ms;
                            self.sidebar_state.row_order = view.session_order.clone();
                            let changed: Vec<_> = view
                                .organization
                                .groups
                                .iter()
                                .filter(|(id, group)| previous_groups.get(*id) != Some(*group))
                                .map(|(id, _)| id.clone())
                                .collect();
                            for id in changed {
                                self.sync_user_session_group(&id);
                            }
                            for id in previous_groups
                                .keys()
                                .filter(|id| !view.organization.groups.contains_key(*id))
                            {
                                self.remove_user_session_group(id);
                            }
                            self.queue_agent_ui_state();
                        }
                        if effect.navigation {
                            let previous_auto_continue_sessions =
                                self.auto_continue_session_ids.clone();
                            self.sidebar_state.collapsed_ids = view.collapsed_project_ids.clone();
                            self.ui_state.sidebar.collapsed_workspace_ids =
                                view.collapsed_workspace_ids.clone();
                            self.sidebar_state.pinned_ids = view.pinned_session_ids.clone();
                            if matches!(
                                mutation,
                                vibex_core::RemoteSidebarOrganizationMutation::SetBotPinned { .. }
                            ) {
                                let pinned_keys = view.bot_pinned_keys.clone();
                                self.ui_state.bot_sidebar.mutate_state_for(
                                    authority,
                                    |bot_state| {
                                        bot_state.pinned_keys = pinned_keys;
                                    },
                                );
                            }
                            if matches!(
                                mutation,
                                vibex_core::RemoteSidebarOrganizationMutation::CreateBotGroup { .. }
                                    | vibex_core::RemoteSidebarOrganizationMutation::RenameBotGroup { .. }
                                    | vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup { .. }
                                    | vibex_core::RemoteSidebarOrganizationMutation::SetBotGroupCollapsed { .. }
                                    | vibex_core::RemoteSidebarOrganizationMutation::MoveBotGroup { .. }
                                    | vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup { .. }
                            ) {
                                let groups = view.bot_custom_groups.clone();
                                let assignments = view.bot_group_assignments.clone();
                                self.ui_state
                                    .bot_sidebar
                                    .mutate_state_for(authority, |bot_state| {
                                        bot_state.groups = groups;
                                        bot_state.bot_group_assignments = assignments;
                                    });
                            }
                            if matches!(
                                mutation,
                                vibex_core::RemoteSidebarOrganizationMutation::SetBotTag { .. }
                            ) {
                                let bot_tags = view.bot_tags.clone();
                                self.ui_state.bot_sidebar.mutate_state_for(
                                    authority,
                                    |bot_state| {
                                        bot_state.bot_tags = bot_tags;
                                    },
                                );
                            }
                            self.ui_state.sidebar.hierarchy_mode = view.hierarchy_mode;
                            self.ui_state.sidebar.workspace_order = view.workspace_order.clone();
                            self.ui_state.sidebar.worktree_titles = view.worktree_titles.clone();
                            self.ui_state.session.auto_continue_session_overrides =
                                view.auto_continue_session_overrides.clone();
                            self.auto_continue_enabled_by_default =
                                view.auto_continue_enabled_by_default;
                            self.ui_state.session.auto_continue_enabled_by_default =
                                view.auto_continue_enabled_by_default;
                            self.auto_continue_disabled_project_ids =
                                view.auto_continue_disabled_project_ids.clone();
                            self.ui_state.session.auto_continue_disabled_project_ids =
                                view.auto_continue_disabled_project_ids.clone();
                            self.auto_continue_session_ids = view.auto_continue_session_ids.clone();
                            self.auto_continue_paused_session_ids =
                                view.auto_continue_paused_session_ids.clone();
                            self.ui_state.session.auto_continue_paused_session_ids =
                                view.auto_continue_paused_session_ids.clone();
                            let removed_ids = previous_auto_continue_sessions
                                .difference(&self.auto_continue_session_ids)
                                .cloned()
                                .collect::<Vec<_>>();
                            for removed_id in removed_ids {
                                self.auto_continue_paused_turn_session_ids
                                    .remove(removed_id.as_str());
                                self.auto_continue_handled_turns.remove(removed_id.as_str());
                                self.auto_continue_probe_tasks.remove(removed_id.as_str());
                                self.auto_continue_probe_attempts
                                    .remove(removed_id.as_str());
                                if let Ok(session_id) = VibexSessionId::parse(removed_id) {
                                    self.cancel_auto_continue_countdown(&session_id);
                                }
                            }
                            for paused_id in self.auto_continue_paused_session_ids.clone() {
                                self.auto_continue_probe_tasks.remove(paused_id.as_str());
                                self.auto_continue_probe_attempts.remove(paused_id.as_str());
                                if let Ok(session_id) = VibexSessionId::parse(paused_id) {
                                    self.cancel_auto_continue_countdown(&session_id);
                                }
                            }
                            let newly_enabled_ids = self
                                .auto_continue_session_ids
                                .difference(&previous_auto_continue_sessions)
                                .cloned()
                                .collect::<Vec<_>>();
                            for added_id in newly_enabled_ids {
                                self.auto_continue_paused_turn_session_ids
                                    .remove(added_id.as_str());
                                self.lift_auto_continue_stop(added_id.as_str());
                                self.auto_continue_handled_turns.remove(added_id.as_str());
                                if let Ok(session_id) = VibexSessionId::parse(added_id) {
                                    self.sync_auto_continue_for_session(&session_id, cx);
                                }
                            }
                            self.queue_agent_ui_state();
                            self.queue_ui_state();
                        }
                        if effect.scheduled
                            && let vibex_core::RemoteSidebarOrganizationMutation::SetScheduledSend {
                                session_id,
                                message_id,
                                scheduled_at_ms,
                            } = &mutation
                        {
                            // The view only reports that an hour moved; the
                            // queue it belongs to and the clock that keeps it
                            // are this shell's, and the message keeps its place
                            // in that queue either way. Window work (re-arming
                            // the schedule clock or releasing a newly due head)
                            // runs through `deferred_queue_work` so this bridge
                            // update never re-enters the workbench entity.
                            if self.set_queued_send_schedule(
                                session_id,
                                *message_id,
                                *scheduled_at_ms,
                                None,
                                cx,
                            ) {
                                deferred_queue_work.push(QueueWorkDeferred::ArmClock);
                                if scheduled_at_ms.is_none_or(|at| at <= unix_timestamp_ms())
                                    && let Ok(session_id) = VibexSessionId::parse(session_id)
                                {
                                    deferred_queue_work.push(QueueWorkDeferred::ReleaseHead {
                                        session_id,
                                        behavior: ComposerQueueDispatchBehavior::Automatic,
                                    });
                                }
                            }
                        }
                        if effect.queue {
                            // The view publishes the queue a client edits; the
                            // queue itself — with the runtime selection and
                            // command a client never sees — is this shell's, so
                            // every edit made through a client lands here.
                            match &mutation {
                                vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend {
                                    session_id,
                                    message_id,
                                    text,
                                    attachments,
                                    mentions,
                                } => {
                                    self.set_queued_send(
                                        session_id,
                                        *message_id,
                                        text,
                                        attachments,
                                        mentions,
                                    );
                                }
                                vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                                    session_id,
                                    message_id,
                                } if self.remove_queued_send(session_id, *message_id) => {
                                    deferred_queue_work.push(QueueWorkDeferred::ArmClock);
                                    if let Ok(session_id) = VibexSessionId::parse(session_id) {
                                        deferred_queue_work.push(QueueWorkDeferred::ReleaseHead {
                                            session_id,
                                            behavior: ComposerQueueDispatchBehavior::Automatic,
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                        // Everything a client does to the queue lands in the
                        // state this shell owns right here, in the same update
                        // that builds the response: a snapshot that reported a
                        // queue the shell had not accepted yet would show the
                        // client its own message missing.
                        //
                        // What needs a window — arming the clock that releases a
                        // scheduled message, stopping a running turn, releasing
                        // a head the reader just unpaused — cannot run here. A
                        // bridge request arrives inside an update of this very
                        // entity, so opening a window and re-entering it panics
                        // on the double lease. Those are collected and run from
                        // one deferred pass once this update has returned.
                        match &mutation {
                            vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                                session_id,
                                paused,
                            } => {
                                if let Ok(session_id) = VibexSessionId::parse(session_id)
                                    && self.set_queue_paused(&session_id, *paused)
                                {
                                    deferred_queue_work.push(QueueWorkDeferred::ReleaseHead {
                                        session_id,
                                        behavior: ComposerQueueDispatchBehavior::ForceNext,
                                    });
                                }
                            }
                            vibex_core::RemoteSidebarOrganizationMutation::SetQueueManual {
                                session_id,
                                manual,
                            } => {
                                if let Ok(session_id) = VibexSessionId::parse(session_id)
                                    && self.set_queue_manual(&session_id, *manual)
                                {
                                    deferred_queue_work.push(QueueWorkDeferred::ReleaseHead {
                                        session_id,
                                        behavior: ComposerQueueDispatchBehavior::Automatic,
                                    });
                                }
                            }
                            vibex_core::RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                                session_id,
                                text,
                                attachments,
                                mentions,
                                desired_runtime,
                            } => {
                                let accepted = VibexSessionId::parse(session_id).ok().is_some_and(
                                    |session_id| {
                                        if self.enqueue_queued_send(
                                            &session_id,
                                            text,
                                            attachments,
                                            mentions,
                                            desired_runtime.as_ref(),
                                        ) {
                                            // A message that is already due — a client
                                            // asking for it now — is released by the
                                            // same pass rather than by a clock that may
                                            // not have been running at all.
                                            deferred_queue_work.push(QueueWorkDeferred::ArmClock);
                                            deferred_queue_work.push(
                                                QueueWorkDeferred::ReleaseHead {
                                                    session_id,
                                                    behavior:
                                                        ComposerQueueDispatchBehavior::Automatic,
                                                },
                                            );
                                            true
                                        } else {
                                            false
                                        }
                                    },
                                );
                                if !accepted {
                                    request.respond(Err(vibex_core::VibexError::conflict(
                                        "composer_queue_runtime_unavailable",
                                        "the session's runtime selection is not ready to queue a message",
                                    )));
                                    return;
                                }
                            }
                            vibex_core::RemoteSidebarOrganizationMutation::MoveQueuedSend {
                                session_id,
                                message_id,
                                before_message_id,
                            } => {
                                if let Ok(session_id) = VibexSessionId::parse(session_id)
                                    && self.move_queued_send(
                                        &session_id,
                                        *message_id,
                                        *before_message_id,
                                    )
                                {
                                    deferred_queue_work.push(QueueWorkDeferred::ArmClock);
                                    deferred_queue_work.push(QueueWorkDeferred::ReleaseHead {
                                        session_id,
                                        behavior: ComposerQueueDispatchBehavior::Automatic,
                                    });
                                }
                            }
                            vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow {
                                message_id,
                                ..
                            } => {
                                deferred_queue_work.push(QueueWorkDeferred::SendNow {
                                    message_id: *message_id,
                                });
                            }
                            _ => {}
                        }
                        if let vibex_core::RemoteSidebarOrganizationMutation::SetSessionAutoContinuePaused {
                            session_ids,
                            paused,
                        } = &mutation
                        {
                            // The view carries the suspension; the countdown that
                            // would otherwise still fire is this shell's, so the
                            // two halves of the state move together — a client
                            // that lifts a suspension here stops the clock that
                            // would have continued the turn on its own.
                            for session_id in session_ids {
                                let Ok(session_id) = VibexSessionId::parse(session_id) else {
                                    continue;
                                };
                                if *paused {
                                    self.pause_auto_continue(&session_id, cx);
                                } else {
                                    self.resume_auto_continue(&session_id, cx);
                                }
                            }
                        }
                        if let vibex_core::RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                            session_id,
                            text,
                            attachments,
                            mentions,
                            scheduled_at_ms,
                            desired_runtime,
                        } = &mutation
                        {
                            // The queue is this shell's, so a client's scheduled
                            // send is taken here: the message waits where every
                            // other held message waits, and the clock that keeps
                            // it is the same one. A client that asked for an hour
                            // it cannot enforce has asked the holder to.
                            let Some(session_id) = VibexSessionId::parse(session_id).ok() else {
                                request.respond(Err(vibex_core::VibexError::validation(
                                    "session_id_invalid",
                                    "the session id is not a Vibex session id",
                                )));
                                return;
                            };
                            let Some(desired_runtime) = desired_runtime
                                .clone()
                                .or_else(|| self.runtime_selection_for_queued_session(&session_id))
                            else {
                                request.respond(Err(vibex_core::VibexError::conflict(
                                    "composer_queue_runtime_unavailable",
                                    "the session's runtime selection is not ready to schedule a message",
                                )));
                                return;
                            };
                            self.composer_queue_serial =
                                self.composer_queue_serial.saturating_add(1).max(1);
                            self.composer_queue.push(ComposerQueueMessage {
                                id: self.composer_queue_serial,
                                session_id,
                                desired_runtime,
                                text: text.clone(),
                                attachments: attachments.clone(),
                                command_invocation: None,
                                scheduled_at_ms: Some(*scheduled_at_ms),
                                mentions: mentions.clone(),
                                dispatch_key: mint_composer_queue_dispatch_key(),
                            });
                            // The clock is the shell's, so the message is
                            // armed on the window that owns it rather than on
                            // whichever pass happened to accept the write.
                            // It goes through the same deferred pass as every
                            // other queue mutation: this handler already runs
                            // inside an update of this entity, and reopening
                            // it from here would take a second lease.
                            deferred_queue_work.push(QueueWorkDeferred::ArmClock);
                            self.publish_sidebar_invalidation();
                            self.composer_queue_changed();
                            cx.notify();
                        }
                        if effect.unread
                            && let vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread {
                                session_ids,
                                unread,
                            } = &mutation
                        {
                            // Another client moved these marks. The authority's
                            // own badge and the client's mark are the same fact
                            // seen from two seats: a session that client read
                            // stops being badged here, and a finished answer it
                            // saw for a session nobody is looking at starts
                            // being badged here — which is the dot that client
                            // drew. The view already holds the new value, so the
                            // shell's set is replaced from it rather than
                            // replayed one id at a time.
                            for session_id in session_ids {
                                if *unread {
                                    self.unread_agent_completion_session_ids
                                        .insert(session_id.clone());
                                    self.unread_agent_message_counts
                                        .entry(session_id.clone())
                                        .or_insert(1);
                                } else {
                                    self.unread_agent_completion_session_ids
                                        .remove(session_id);
                                    self.unread_agent_message_counts.remove(session_id);
                                }
                            }
                        }
                        self.invalidate_sidebar_projection_cache();
                        self.publish_sidebar_invalidation();
                        cx.notify();
                        let mut snapshot =
                            self.sidebar_organization_view_for(authority).to_remote();
                        snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
                        snapshot.repo_hub_enabled = true;
                        snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
                        request.respond(Ok(snapshot));
                        self.run_deferred_queue_work(deferred_queue_work, cx);
                    }
                    // The request was already reflected in the tree — a toggle
                    // that raced the authoritative refresh, a drop that landed
                    // in place. Nothing changed, so skip the persist and the
                    // invalidation round trip and just hand back the current
                    // snapshot for the client to resynchronize with.
                    Ok(SidebarMutationOutcome::AlreadyApplied) => {
                        let mut snapshot =
                            self.sidebar_organization_view_for(authority).to_remote();
                        snapshot.vibex_bot_enabled = self.ui_state.bot_sidebar.enabled;
                        snapshot.repo_hub_enabled = true;
                        snapshot.workflows_enabled = self.ui_state.developer.workflows_beta;
                        request.respond(Ok(snapshot));
                    }
                    Err(rejection) => request.respond(Err(sidebar_mutation_error(rejection))),
                }
            }
        }
    }

    /// Runs the queue work a bridge mutation could not do inside its own
    /// update.
    ///
    /// The window is opened on the next turn of the loop, once the update that
    /// accepted the mutation has returned its lease. Everything here is a
    /// consequence of state that stored change already made, so a shell that
    /// has no window, or a window that closed in between, simply leaves the
    /// queue as it stands: the messages are held, which is the safe direction.
    pub(in crate::app) fn run_deferred_queue_work(
        &mut self,
        work: Vec<QueueWorkDeferred>,
        cx: &mut Context<Self>,
    ) {
        if work.is_empty() {
            return;
        }
        let Some(handle) = self.window_handle else {
            return;
        };
        // Deferred so the lease the bridge request holds has been returned:
        // this update is the one that re-enters the workbench, and re-entering
        // it *while* it is already being updated is the panic this path exists
        // to avoid.
        let entity = cx.weak_entity();
        cx.defer(move |cx| {
            // The window is opened first, because only it can hand out the
            // `App` a send needs; the workbench is then updated once, inside
            // that window, with the request's own lease long gone.
            let _ = cx.update_window(handle, move |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    let mut release: Vec<(VibexSessionId, ComposerQueueDispatchBehavior)> =
                        Vec::new();
                    let mut arm_clock = false;
                    let mut send_now: Vec<u64> = Vec::new();
                    for item in work {
                        match item {
                            QueueWorkDeferred::ArmClock => arm_clock = true,
                            QueueWorkDeferred::ReleaseHead {
                                session_id,
                                behavior,
                            } => release.push((session_id, behavior)),
                            QueueWorkDeferred::SendNow { message_id } => {
                                send_now.push(message_id);
                            }
                        }
                    }
                    if arm_clock {
                        this.start_message_schedule_timer(window, cx);
                    }
                    for (session_id, behavior) in release {
                        this.release_queue_after_hold_lifted(&session_id, behavior, window, cx);
                    }
                    // A send-now is the one gesture allowed to overtake the
                    // queue, and it is the panel's own arrow: prefer native
                    // steering when the live turn supports it and fall back to
                    // interrupting the running turn and resending otherwise.
                    for message_id in send_now {
                        this.send_queued_message_now(message_id, window, cx);
                    }
                    cx.notify();
                });
            });
        });
    }

    pub(in crate::app) fn start_sidebar_auto_archive_schedule(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_auto_archive_task.is_some() {
            return;
        }
        self.sidebar_auto_archive_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| loop {
                cx.background_executor()
                    .timer(SIDEBAR_AUTO_ARCHIVE_CHECK_INTERVAL)
                    .await;
                let active = entity
                    .update(cx, |this, cx| {
                        let now_ms = unix_timestamp_ms();
                        let folded = this.apply_sidebar_scheduled_archives(now_ms);
                        // The same tick owns both ways a session leaves the
                        // working list: the folder's scheduled move, which only
                        // rearranges the sidebar, and the archive window, which
                        // retires the row for good until it is restored.
                        let retired = this.apply_auto_archive_sessions(now_ms, cx);
                        if folded || retired {
                            this.invalidate_sidebar_projection_cache();
                            this.publish_sidebar_invalidation();
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !active {
                    break;
                }
            },
        ));
    }

    /// Schedules a deferred window pass to evaluate ready composer queue
    /// entries, arm the schedule timer, and adopt a restored queue without
    /// waiting for GPUI to invoke [`Self::render`].
    ///
    /// When the Desktop app is minimized, occluded, hidden on another Space, or
    /// screen-locked while the user operates from Mobile, GPUI may stop calling
    /// `render()`. Relying solely on `render()` to drain
    /// `composer_queue_ready_after_continuation_session_ids` would strand
    /// auto-send queued messages indefinitely after a turn finishes.
    pub(in crate::app) fn schedule_composer_queue_flush(&mut self, cx: &mut Context<Self>) {
        if self.composer_queue_flush_scheduled || self.remote_authority_dispatches_composer_queue()
        {
            return;
        }
        let has_ready_work = !self
            .composer_queue_ready_after_continuation_session_ids
            .is_empty()
            || !self.composer_queue_steering_dispatches.is_empty()
            || (self.composer_queue_restore_pending && self.sessions_loaded)
            || (self.message_schedule_task.is_none()
                && self
                    .composer_queue
                    .iter()
                    .any(|message| message.scheduled_at_ms.is_some()));
        if !has_ready_work {
            return;
        }
        let Some(handle) = self.window_handle else {
            return;
        };
        let entity = cx.weak_entity();
        self.composer_queue_flush_scheduled = true;
        cx.defer(move |cx| {
            let window_entity = entity.clone();
            let updated = cx.update_window(handle, move |_, window, cx| {
                let _ = window_entity.update(cx, |this, cx| {
                    this.composer_queue_flush_scheduled = false;
                    this.adopt_restored_composer_queue_if_ready(window, cx);
                    this.start_message_schedule_timer(window, cx);
                    this.flush_composer_queue_dispatches_after_continuation(window, cx);
                    cx.notify();
                });
            });
            if updated.is_err() {
                let _ = entity.update(cx, |this, _| {
                    this.composer_queue_flush_scheduled = false;
                });
            }
        });
    }

    pub(in crate::app) fn apply_loaded_ui_state(
        &mut self,
        mut state: DesktopUiStateV1,
        cx: &mut Context<Self>,
    ) {
        apply_layout_memory_preference(&mut state);
        normalize_empty_preview_visibility(&mut state);
        match vibex_desktop_runtime::network_proxy::initialize(&state.network_proxy) {
            Ok(normalized) => state.network_proxy = normalized,
            Err(error) => {
                self.persistence_note = Some(
                    locale::text(
                        "Saved network proxy settings were invalid and have been disabled.",
                        "已保存的网络代理设置无效，已禁用。",
                        "已儲存的網路代理設定無效，已停用。",
                    )
                    .to_string(),
                );
                eprintln!(
                    "vibex-network-proxy: ignored invalid loaded proxy configuration: {error}"
                );
                state.network_proxy = NetworkProxyUiState::default();
            }
        }
        let auto_continue_enabled_by_default = state.session.auto_continue_enabled_by_default;
        let auto_continue_default_project_ids = state.session.auto_continue_project_ids.clone();
        let auto_continue_disabled_project_ids =
            state.session.auto_continue_disabled_project_ids.clone();
        let auto_continue_session_ids = restored_auto_continue_session_ids(&state.session);
        let auto_continue_paused_session_ids =
            state.session.auto_continue_paused_session_ids.clone();
        let auto_continue_stopped_session_ids =
            state.session.auto_continue_stopped_session_ids.clone();
        let selected_session_id = state
            .workbench
            .selected_session_id
            .as_deref()
            .and_then(|id| VibexSessionId::parse(id).ok());
        let code_font_family = state
            .appearance
            .code_font
            .family
            .clone()
            .unwrap_or_else(|| crate::theme::default_mono_font_family().to_string());
        let code_font_size = state.appearance.code_font.size;
        let selected_font_families = [
            state.appearance.interface_font.family.as_deref(),
            state.appearance.code_font.family.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if let Err(error) =
            crate::platform::load_selected_font_families(cx, &selected_font_families)
        {
            eprintln!("vibex-fonts: {error}");
        }
        let early_recommendations_dismissed = self.ui_state.route_group_recommendations_dismissed
            && !state.route_group_recommendations_dismissed;
        if early_recommendations_dismissed {
            state.route_group_recommendations_dismissed = true;
        }
        if state.sidebar.repo_hub_sidebar_disabled && state.workbench.active_tab == "forge" {
            state.workbench.active_tab = "agent".to_string();
        }
        if !state.developer.workflows_beta && state.workbench.active_tab == "workflows" {
            state.workbench.active_tab = "agent".to_string();
        }
        let early_workspace_layouts = std::mem::take(&mut self.ui_state.workspace_layouts);
        self.ui_state = state;
        for (owner, layout) in early_workspace_layouts {
            self.ui_state.workspace_layouts.insert(owner, layout);
        }
        let active_authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state
            .bot_sidebar
            .switch_authority(&active_authority);
        self.ui_state.composer.switch_authority(&active_authority);
        if !self.ui_state.bot_sidebar.enabled {
            self.bot_shell.bot_mode = false;
        } else if !self.bot_shell.mode_manually_chosen {
            let default_bot_mode = self
                .ui_state
                .workbench
                .sidebar_mode_tab_order
                .default_bot_mode(true);
            self.bot_shell.bot_mode = default_bot_mode;
            if default_bot_mode && self.bot_shell.last_non_bot_session_id.is_none() {
                self.bot_shell.last_non_bot_session_id = selected_session_id.clone();
            }
        }
        self.evict_side_chat_sessions_from_sidebar();
        if !self.onboarding.reentry {
            if !self.ui_state.onboarding.should_show_on_launch() {
                self.onboarding.open = false;
            } else if self.onboarding.open {
                self.onboarding.step =
                    onboarding::OnboardingStep::from_index(self.ui_state.onboarding.last_step);
            }
            self.sync_onboarding_welcome_carousel(cx);
        }
        // The window is only known once the saved state is in memory, and the
        // overview load that applies it can already have finished — a remote
        // authority boots before this file is read. Re-arm the launch pass so
        // the first check runs under the window the reader saved, not under
        // the default the previous load happened to see.
        if self.ui_state.session.auto_archive_after_days.is_some() {
            self.auto_archive_pass_pending = true;
        }
        // The pre-send queue is the one part of the shell state that must be
        // back in memory before the first frame: a message the reader already
        // committed to sending cannot wait for a session list to be shown again.
        // The persisted copy stays where it is until the restored queue is
        // adopted, so a launch that never gets that far still leaves it on disk.
        let restored_queue = self.ui_state.composer.queue.clone();
        self.restore_composer_queue_for_local_authority(restored_queue);
        self.sync_agent_streaming_surface_visibility();
        if let Some(config) = self.config.as_ref() {
            self.ui_state.desktop_behavior.launch_at_login =
                launch_at_login_enabled(&config.application_id);
        }
        self.auto_continue_enabled_by_default = auto_continue_enabled_by_default;
        self.auto_continue_default_project_ids = auto_continue_default_project_ids;
        self.auto_continue_disabled_project_ids = auto_continue_disabled_project_ids;
        self.auto_continue_session_ids = auto_continue_session_ids;
        self.auto_continue_paused_session_ids = auto_continue_paused_session_ids;
        self.auto_continue_stopped_session_ids = auto_continue_stopped_session_ids.clone();
        // The reload describes the same unfinished turns the launch did, so a
        // stop that was durably recorded holds them back here too.
        self.auto_continue_paused_turn_session_ids
            .extend(auto_continue_stopped_session_ids);
        if self.sessions_loaded {
            self.rehydrate_auto_continue_session_ids();
            let auto_continue_sessions = self
                .sessions
                .iter()
                .chain(self.delegated_sessions.values())
                .filter(|session| self.auto_continue_session_ids.contains(session.id.as_str()))
                .map(|session| session.id.clone())
                .collect::<Vec<_>>();
            for session_id in auto_continue_sessions {
                self.sync_auto_continue_for_session(&session_id, cx);
            }
        }
        self.sidebar_state.row_order = self.ui_state.sidebar.session_order.clone();
        self.sidebar_state.pinned_ids = self.ui_state.sidebar.pinned_session_ids.clone();
        self.sidebar_state.collapsed_ids = self.ui_state.sidebar.collapsed_project_ids.clone();
        self.sidebar_state.selected_ids.clear();
        self.invalidate_sidebar_projection_cache();
        let selected_session_id = selected_session_id.and_then(|sid| {
            if self.is_side_chat_session_id(sid.as_str()) {
                self.side_chat_parent_session_id(&sid)
                    .filter(|parent| !self.is_side_chat_session_id(parent.as_str()))
            } else {
                Some(sid)
            }
        });
        self.selected_session_id = selected_session_id;
        self.navigation_history =
            NavigationHistory::new(self.current_workbench_route(), WORKBENCH_NAVIGATION_LIMIT);
        self.appearance_reload_pending = true;
        let preview = self.ui_state.preview.layout.clone();
        let parked_previews = self.ui_state.preview.layout_scopes.clone();
        let preview_owner = self.restored_workspace_state_owner();
        self.workspace_layout_owner = preview_owner.clone();
        let recovery = self.ui_state.preview.editor_recovery.clone();
        let editor_soft_wrap = self.ui_state.preview.editor_soft_wrap;
        let editor_show_whitespaces = self.ui_state.preview.editor_show_whitespaces;
        let editor_autosave = self.ui_state.preview.editor_autosave;
        let editor_autosave_delay_ms = self.ui_state.preview.editor_autosave_delay_ms;
        let workspace_id = self.ui_state.workbench.selected_workspace_id.clone();
        let browser_preferences = self.ui_state.browser.clone();
        let editor_tab_display_mode = self.ui_state.workbench.editor_tab_display_mode;
        let repo_hub_git_card = self.ui_state.workbench.repo_hub_git_branch_card;
        let repo_hub_default_tab =
            repo_hub_tab_from_default(self.ui_state.workbench.repo_hub_default_tab);
        let repo_hub_workspace_id = self
            .ui_state
            .workbench
            .repo_hub_workspace_id
            .as_deref()
            .and_then(|id| vibex_core::WorkspaceId::parse(id).ok());
        let repo_hub_state = self.ui_state.workbench.repo_hub.clone();
        let right_rail_mode = right_rail_mode_from_activity_id(
            self.ui_state.right_rail.selected_activity_id.as_deref(),
        );
        self.right_rail_mode = right_rail_mode;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.restore_persisted_state(
                preview,
                preview_owner,
                parked_previews,
                recovery,
                workspace_id,
                code_font_family,
                code_font_size,
                editor_soft_wrap,
                editor_show_whitespaces,
                editor_autosave,
                editor_autosave_delay_ms,
                cx,
            );
            workbench.set_browser_preferences(browser_preferences, cx);
            workbench.set_editor_tab_display_mode(editor_tab_display_mode, cx);
            workbench.right_rail_mode = right_rail_mode;
            workbench.set_repo_hub_enabled(repo_hub_git_card, cx);
        });
        self.forge_hub_view.update(cx, |hub, cx| {
            hub.restore_persisted_state(
                repo_hub_default_tab,
                repo_hub_workspace_id,
                repo_hub_state,
                false,
                cx,
            );
        });
        self.code_right_rail.update(cx, |right_rail, cx| {
            right_rail.set_mode(right_rail_mode, cx)
        });
        let agent_tools = self.ui_state.agent_tools.clone();
        let agent_update_settings = self.ui_state.desktop_behavior.agent_updates.clone();
        let route_group_order = self.ui_state.composer.route_group_order.clone();
        let recommendations_dismissed = self.ui_state.route_group_recommendations_dismissed;
        let local_ready = self.local_authority().is_some();
        self.management_view.update(cx, |management, cx| {
            management.set_agent_tools(agent_tools, local_ready, cx);
            management.set_agent_update_settings(agent_update_settings, cx);
            management.set_route_group_order(route_group_order, cx);
            management.set_route_group_recommendations_dismissed(recommendations_dismissed, cx);
        });
        if early_recommendations_dismissed {
            self.flush_ui_state_now();
        }
    }

    pub(in crate::app) fn attach_update_status(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        let service = runtime.app_update();
        if let Ok(build_channel) = release_channel() {
            let desired = effective_update_channel_for_preference(
                build_channel,
                self.ui_state.desktop_behavior.update_channel,
                env!("CARGO_PKG_VERSION"),
            );
            service.set_channel(desired);
        }
        let mut updates = service.subscribe();
        self.apply_update_snapshot(updates.borrow_and_update().clone(), cx);
        let (signal_tx, mut signal_rx) = mpsc::channel(8);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            while updates.changed().await.is_ok() {
                let snapshot = updates.borrow_and_update().clone();
                if signal_tx.send(snapshot).await.is_err() {
                    break;
                }
            }
        });
        self.update_status_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(snapshot) = signal_rx.recv().await {
                    if entity
                        .update(cx, |this, cx| this.apply_update_snapshot(snapshot, cx))
                        .is_err()
                    {
                        break;
                    }
                }
                drop(signal_rx);
                let _ = runner.await;
            },
        ));

        let agent_monitor = runtime.agent_updates();
        agent_monitor.set_settings(self.ui_state.desktop_behavior.agent_updates.clone());
        let tokio_handle = gpui_tokio::Tokio::handle(cx);
        let reconcile_monitor = agent_monitor.clone();
        // `reconcile_all_from_db` opens SQLite with a 15-second busy timeout;
        // run it on the blocking pool so startup write contention never stalls
        // the UI message loop. The watch subscriber below picks up the result.
        tokio_handle.spawn_blocking(move || {
            reconcile_monitor.reconcile_all_from_db();
        });
        let _ = agent_monitor.start_background_loop(&tokio_handle);
        let mut agent_updates = agent_monitor.subscribe();
        self.apply_agent_update_snapshot(agent_updates.borrow_and_update().clone(), cx);
        let (agent_signal_tx, mut agent_signal_rx) = mpsc::channel(8);
        let agent_runner = gpui_tokio::Tokio::spawn(cx, async move {
            while agent_updates.changed().await.is_ok() {
                let snapshot = agent_updates.borrow_and_update().clone();
                if agent_signal_tx.send(snapshot).await.is_err() {
                    break;
                }
            }
        });
        self.agent_update.status_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(snapshot) = agent_signal_rx.recv().await {
                    if entity
                        .update(cx, |this, cx| {
                            this.apply_agent_update_snapshot(snapshot, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                drop(agent_signal_rx);
                let _ = agent_runner.await;
            },
        ));

        let mut governance_rx = runtime.subscribe_plugin_governance_events();
        let governance_home_dir = runtime.config().home_dir.clone();
        let (governance_signal_tx, mut governance_signal_rx) = mpsc::channel(4);
        let governance_runner = gpui_tokio::Tokio::spawn(cx, async move {
            loop {
                match governance_rx.recv().await {
                    Ok(event) => {
                        if governance_signal_tx.send(event).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        self.plugin_advisory_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(event) = governance_signal_rx.recv().await {
                    let home_dir = governance_home_dir.clone();
                    if entity
                        .update(cx, |this, cx| {
                            this.handle_plugin_governance_event(event, home_dir, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                drop(governance_signal_rx);
                let _ = governance_runner.await;
            },
        ));
    }

    pub(in crate::app) fn handle_plugin_governance_event(
        &mut self,
        event: vibex_desktop_runtime::PluginGovernancePollEvent,
        home_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let has_quarantines = !event.newly_quarantined.is_empty();
        let has_updates = !event.applied_updates.is_empty();

        if has_quarantines {
            for advisory in &event.newly_quarantined {
                self.plugin_slots.dispose_plugin(&advisory.plugin_id, cx);
            }
        }
        if has_quarantines || has_updates {
            self.refresh_plugin_slots(cx);
            theme::reapply_installed_themes(&home_dir, None, cx);
            self.reload_settings_theme_palette_cards(cx);
            self.sync_workbench_window_backdrop_from_handle(cx);
        }

        let pending_candidates = event.pending_candidates;
        if self.management_targets_local_runtime() {
            self.management_view.update(cx, |management, cx| {
                management.apply_background_plugin_governance(
                    pending_candidates,
                    has_quarantines || has_updates,
                    cx,
                );
            });
        }

        if has_quarantines {
            let summary_list = event
                .newly_quarantined
                .iter()
                .map(|adv| format!("{} ({})", adv.plugin_id.as_str(), adv.advisory_id))
                .collect::<Vec<_>>()
                .join(", ");
            let title = locale::text(
                "Plugin disabled by security advisory",
                "安全通告已自动禁用插件",
                "安全通告已自動停用外掛",
            );
            let body = format!("{summary_list} — {}", event.newly_quarantined[0].reason);
            let message = format!("{title}: {body}");
            if cx.active_window().is_some() {
                let hint = hint_notification(NotificationType::Error, message);
                let _ = self.push_hint_to_mounted_window(hint, false, cx);
            } else if self.ui_state.desktop_behavior.notifications_enabled {
                cx.show_system_notification(SystemNotification {
                    tag: SharedString::from(format!(
                        "plugin-advisory:{}",
                        event.newly_quarantined[0].advisory_id
                    )),
                    title: SharedString::from(title),
                    body: SharedString::from(body),
                    actions: Vec::new(),
                });
            }
        } else if has_updates {
            let updated_list = event
                .applied_updates
                .iter()
                .map(|p| format!("{} v{}", p.display_name, p.installed_version))
                .collect::<Vec<_>>()
                .join(", ");
            let title = locale::text(
                "Plugins updated automatically",
                "插件已自动更新",
                "外掛已自動更新",
            );
            let message = format!("{title}: {updated_list}");
            if cx.active_window().is_some() {
                let hint = hint_notification(NotificationType::Info, message);
                let _ = self.push_hint_to_mounted_window(hint, false, cx);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn apply_update_snapshot(
        &mut self,
        snapshot: UpdateSnapshot,
        cx: &mut Context<Self>,
    ) {
        if snapshot.seq < self.update_snapshot.seq {
            return;
        }
        self.update_snapshot = snapshot;
        self.sync_update_panel(cx);
        self.maybe_auto_download(cx);
        cx.notify();
    }

    pub(in crate::app) fn apply_agent_update_snapshot(
        &mut self,
        snapshot: AgentUpdateSummarySnapshot,
        cx: &mut Context<Self>,
    ) {
        if snapshot.seq < self.agent_update.snapshot.seq {
            return;
        }
        let pending_notice = snapshot
            .last_notice
            .clone()
            .filter(|notice| notice.notice_seq > self.agent_update.last_handled_notice_seq);
        let should_refresh_management = self.local_authority().is_some()
            && agent_updates::snapshot_mutated_installations(
                &self.agent_update.snapshot,
                &snapshot,
            );
        if let Some(notice) = pending_notice.as_ref() {
            self.agent_update.last_handled_notice_seq = notice.notice_seq;
        }
        self.agent_update.snapshot = snapshot.clone();
        self.sync_update_panel(cx);
        if should_refresh_management {
            self.load_agent_overview(cx);
            self.management_view
                .update(cx, |management, cx| management.refresh(cx));
        }

        if let Some(notice) = pending_notice {
            if notice.from_manual_check {
                let (tone, message) = agent_updates::format_manual_check_toast(&snapshot, &notice);
                self.push_agent_update_toast(tone, message, cx);
            } else {
                if let Some((tone, message)) = agent_updates::format_background_toast(&notice) {
                    self.push_agent_update_toast(tone, message, cx);
                }
                if cx.active_window().is_none()
                    && self.ui_state.desktop_behavior.notifications_enabled
                    && self
                        .ui_state
                        .desktop_behavior
                        .agent_updates
                        .notify_os_enabled
                    && let Some(body) =
                        agent_updates::format_os_notification_body(&notice.newly_available)
                {
                    cx.show_system_notification(SystemNotification {
                        tag: SharedString::from("vibex-managed-agent-updates"),
                        title: SharedString::from("Vibex"),
                        body: SharedString::from(body),
                        actions: Vec::new(),
                    });
                }
            }
        }
        cx.notify();
    }

    /// Routes `hint` to the active window when it mounts a [`hint_layer`],
    /// falling back to this workbench's main window (and any other window with
    /// a `Base Root`) so focused frameless floating windows like the Bot Live
    /// Co-Pilot companion pill or overlay never panic on `Root::read`.
    ///
    /// When `allow_inactive_fallback` is `false`, returns `false` immediately
    /// if no Vibex window is active so backgrounded notifications still route
    /// to OS-level system notifications.
    pub(in crate::app) fn push_hint_to_mounted_window(
        &self,
        mut hint: hint_layer::Hint,
        allow_inactive_fallback: bool,
        cx: &mut App,
    ) -> bool {
        let active = cx.active_window();
        if active.is_none() && !allow_inactive_fallback {
            return false;
        }
        let mut candidates = Vec::new();
        if let Some(handle) = active {
            candidates.push(handle);
        }
        if let Some(main_handle) = self.window_handle
            && !candidates.contains(&main_handle)
        {
            candidates.push(main_handle);
        }
        for handle in cx.windows() {
            if !candidates.contains(&handle) {
                candidates.push(handle);
            }
        }
        for handle in candidates {
            let mut slot = Some(hint);
            match cx.update_window(handle, |_, window, cx| {
                let candidate = slot.take().expect("hint slot populated");
                hint_layer::try_push(window, candidate, cx)
            }) {
                Ok(Ok(())) => return true,
                Ok(Err(returned)) => hint = *returned,
                Err(_) => match slot.take() {
                    Some(returned) => hint = returned,
                    None => return false,
                },
            }
        }
        false
    }

    pub(in crate::app) fn push_agent_update_toast(
        &self,
        tone: NotificationType,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let _ = self.push_hint_to_mounted_window(hint_notification(tone, message), true, cx);
    }

    pub(in crate::app) fn active_remote_authority_label(&self) -> Option<String> {
        if self.local_authority().is_some() {
            return None;
        }
        let client = self.remote_client.as_ref()?;
        Some(
            self.runtime_registry
                .remote(&client.runtime_id)
                .and_then(|entry| entry.display_name.clone())
                .or_else(|| {
                    client
                        .backend
                        .transport()
                        .server_info()
                        .map(|info| info.server_display_name)
                })
                .unwrap_or_else(|| client.runtime_id.clone()),
        )
    }

    pub(in crate::app) fn remote_supports_management_op(
        &self,
        op: vibex_backend::BackendOperation,
    ) -> bool {
        self.local_authority().is_none()
            && self
                .backend
                .as_ref()
                .is_some_and(|backend| backend.capabilities().management.supports(op))
    }

    pub(in crate::app) fn agent_updates_available(&self) -> bool {
        self.local_authority().is_some()
            || self.remote_supports_management_op(
                vibex_backend::BackendOperation::ManagementAgentUpdates,
            )
    }

    pub(in crate::app) fn effective_agent_update_settings(
        &self,
    ) -> vibex_core::AgentUpdateSettings {
        if self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementAgentUpdates)
            && let Some(remote) = self.agent_update.remote_settings.as_ref()
        {
            return remote.clone();
        }
        self.ui_state.desktop_behavior.agent_updates.clone()
    }

    pub(in crate::app) fn effective_network_proxy(&self) -> NetworkProxyUiState {
        if self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementNetworkProxy)
            && let Some(remote) = self.remote_network_proxy.as_ref()
        {
            return remote.clone();
        }
        self.ui_state.network_proxy.clone()
    }

    pub(in crate::app) fn refresh_remote_agent_updates(&mut self, cx: &mut Context<Self>) {
        if !self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementAgentUpdates)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let authority_generation = self.authority_generation;
        let management = backend.management().clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let snapshot = management.agent_update_snapshot().await;
            let settings = management.agent_update_settings().await;
            (snapshot, settings)
        });
        self.agent_update.remote_sync_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_update.remote_sync_task = None;
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    if let Ok((snapshot_res, settings_res)) = outcome {
                        if let Ok(settings) = settings_res {
                            this.agent_update.remote_settings = Some(settings.clone());
                            this.management_view.update(cx, |management, cx| {
                                management.set_agent_update_settings(settings, cx);
                            });
                        }
                        if let Ok(snapshot) = snapshot_res {
                            this.apply_agent_update_snapshot(snapshot, cx);
                        }
                        this.settings_view.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    }
                });
            },
        ));
    }

    pub(in crate::app) fn refresh_remote_network_proxy(&mut self, cx: &mut Context<Self>) {
        if !self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementNetworkProxy)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let authority_generation = self.authority_generation;
        let management = backend.management().clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { management.get_network_proxy().await });
        self.remote_network_proxy_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.remote_network_proxy_task = None;
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    if let Ok(Ok(config)) = outcome {
                        this.remote_network_proxy =
                            Some(vibex_desktop_runtime::network_proxy::from_wire(&config));
                        this.settings_view.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    }
                });
            },
        ));
    }

    pub(in crate::app) fn sync_remote_plugin_themes(&mut self, cx: &mut Context<Self>) {
        if self.local_authority().is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(local_home) = self.config.as_ref().map(|config| config.home_dir.clone()) else {
            return;
        };
        let authority_generation = self.authority_generation;
        let plugin = backend.plugin().clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { plugin.list_enabled_plugin_themes().await });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    if let Ok(Ok(payloads)) = outcome {
                        this.apply_remote_plugin_themes_with_authoring(&local_home, payloads, cx);
                    }
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn sync_agent_update_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.effective_agent_update_settings();
        if let Some(runtime) = self.local_authority() {
            runtime.agent_updates().set_settings(settings.clone());
        } else if self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementAgentUpdates)
            && let Some(backend) = self.backend.clone()
        {
            let management = backend.management().clone();
            let authority_generation = self.authority_generation;
            let payload = settings.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                management
                    .set_agent_update_settings(MutationRequest::new(payload))
                    .await
            });
            self.agent_update.remote_sync_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let outcome = runner.await;
                    let _ = entity.update(cx, |this, cx| {
                        this.agent_update.remote_sync_task = None;
                        if this.authority_generation != authority_generation {
                            return;
                        }
                        match outcome {
                            Ok(Ok(saved)) => {
                                this.agent_update.remote_settings = Some(saved);
                                this.refresh_remote_agent_updates(cx);
                            }
                            Ok(Err(error)) => {
                                this.push_agent_update_toast(
                                    NotificationType::Error,
                                    format!("{}: {}", error.code, error.message),
                                    cx,
                                );
                            }
                            Err(_) => {}
                        }
                        cx.notify();
                    });
                },
            ));
        }
        self.management_view.update(cx, |management, cx| {
            management.set_agent_update_settings(settings, cx);
        });
    }

    pub(in crate::app) fn agent_update_surfaces_enabled(&self) -> bool {
        self.effective_agent_update_settings().show_update_prompts
    }

    pub(in crate::app) fn agent_update_entry_visible(&self) -> bool {
        self.agent_update_surfaces_enabled()
            && (self.agent_update.snapshot.actionable_count() > 0
                || (self.update_panel_open && self.agent_update.snapshot.should_show_entry()))
    }

    pub(in crate::app) fn request_agent_update_check(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime) = self.local_authority() {
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                runtime
                    .agent_updates()
                    .check_all(AgentUpdateCheckReason::ManualAll)
                    .await
            });
            self.spawn_agent_update_action_task(runner, cx);
            return;
        }
        if self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementAgentUpdates)
            && let Some(backend) = self.backend.clone()
        {
            let management = backend.management().clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                management
                    .check_all_agent_updates(AgentUpdateCheckReason::ManualAll)
                    .await
                    .map_err(|err| vibex_core::VibexError::process(err.code, err.message))
            });
            self.spawn_agent_update_action_task(runner, cx);
            return;
        }
        self.push_agent_update_toast(
            NotificationType::Info,
            locale::text(
                "Managed Agent update checks are unavailable on this runtime.",
                "当前运行时暂不支持托管 Agent 更新检查。",
                "目前執行階段暫不支援託管 Agent 更新檢查。",
            )
            .to_string(),
            cx,
        );
    }

    pub(in crate::app) fn refresh_update_panel_checks(&mut self, cx: &mut Context<Self>) {
        let can_check_app = self.runtime.is_some()
            && matches!(
                self.update_snapshot.state,
                UpdateState::Idle
                    | UpdateState::Available { .. }
                    | UpdateState::Unsupported { .. }
                    | UpdateState::Error { .. }
            );
        if can_check_app {
            self.request_update_check(cx);
        }
        if self.agent_updates_available() && !self.agent_update.snapshot.checking {
            self.request_agent_update_check(cx);
        }
    }

    pub(in crate::app) fn handle_agent_update_panel_action(
        &mut self,
        action: AgentUpdatePanelAction,
        cx: &mut Context<Self>,
    ) {
        if let Some(runtime) = self.local_authority() {
            match action {
                AgentUpdatePanelAction::SkipVersion { agent_id, version } => {
                    self.ui_state
                        .desktop_behavior
                        .agent_updates
                        .ignore_version(agent_id.as_str(), version.clone());
                    self.queue_ui_state();
                    runtime.agent_updates().skip_version(&agent_id, version);
                    self.sync_agent_update_settings(cx);
                    self.sync_update_panel(cx);
                    cx.notify();
                }
                AgentUpdatePanelAction::CancelPending(agent_id) => {
                    runtime.agent_updates().cancel_pending(&agent_id);
                    cx.notify();
                }
                AgentUpdatePanelAction::UpdateAll => {
                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                        runtime.agent_updates().update_all().await
                    });
                    self.spawn_agent_update_action_task(runner, cx);
                }
                AgentUpdatePanelAction::UpdateOne(agent_id) => {
                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                        runtime.agent_updates().update_agent(agent_id).await
                    });
                    self.spawn_agent_update_action_task(runner, cx);
                }
                AgentUpdatePanelAction::Rollback(agent_id) => {
                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                        runtime.agent_updates().rollback_agent(agent_id).await
                    });
                    self.spawn_agent_update_action_task(runner, cx);
                }
            }
            return;
        }
        if !self
            .remote_supports_management_op(vibex_backend::BackendOperation::ManagementAgentUpdates)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let management = backend.management().clone();
        match action {
            AgentUpdatePanelAction::SkipVersion { agent_id, version } => {
                let mut next_settings = self.effective_agent_update_settings();
                next_settings.ignore_version(agent_id.as_str(), version.clone());
                self.agent_update.remote_settings = Some(next_settings);
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    management
                        .skip_agent_version(MutationRequest::new((agent_id, version)))
                        .await
                        .map_err(|err| vibex_core::VibexError::process(err.code, err.message))
                });
                self.spawn_agent_update_action_task(runner, cx);
                self.sync_agent_update_settings(cx);
            }
            AgentUpdatePanelAction::CancelPending(agent_id) => {
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    management
                        .cancel_pending_agent_update(MutationRequest::new(agent_id))
                        .await
                        .map_err(|err| vibex_core::VibexError::process(err.code, err.message))
                });
                self.spawn_agent_update_action_task(runner, cx);
            }
            AgentUpdatePanelAction::UpdateAll => {
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    management
                        .update_all_agents(MutationRequest::new(()))
                        .await
                        .map_err(|err| vibex_core::VibexError::process(err.code, err.message))
                });
                self.spawn_agent_update_action_task(runner, cx);
            }
            AgentUpdatePanelAction::UpdateOne(agent_id) => {
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    management
                        .update_agent(MutationRequest::new(agent_id))
                        .await
                        .map_err(|err| vibex_core::VibexError::process(err.code, err.message))
                });
                self.spawn_agent_update_action_task(runner, cx);
            }
            AgentUpdatePanelAction::Rollback(agent_id) => {
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    management
                        .rollback_agent(MutationRequest::new(agent_id))
                        .await
                        .map_err(|err| vibex_core::VibexError::process(err.code, err.message))
                });
                self.spawn_agent_update_action_task(runner, cx);
            }
        }
    }

    pub(in crate::app) fn spawn_agent_update_action_task(
        &mut self,
        runner: Task<
            Result<vibex_core::VibexResult<AgentUpdateSummarySnapshot>, gpui_tokio::JoinError>,
        >,
        cx: &mut Context<Self>,
    ) {
        let authority_generation = self.authority_generation;
        self.agent_update.action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_update.action_task = None;
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(snapshot)) => {
                            if this.local_authority().is_none() {
                                this.apply_agent_update_snapshot(snapshot, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            this.push_agent_update_toast(
                                NotificationType::Error,
                                format!("{}: {}", error.code, error.message),
                                cx,
                            );
                        }
                        Err(error) => {
                            this.push_agent_update_toast(
                                NotificationType::Error,
                                format!("Managed Agent update task failed: {error}"),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Whether update surfaces may appear at all.
    ///
    /// Automatic updates always show their progress; otherwise the title-bar
    /// entry and panel follow the update-prompts preference. With both off a
    /// discovered release stays silent.
    pub(in crate::app) fn update_surfaces_enabled(&self) -> bool {
        self.ui_state.desktop_behavior.auto_update
            || self.ui_state.desktop_behavior.show_update_prompts
    }

    /// Close the title-bar panel when its release is gone or prompts are off.
    ///
    /// Discovering a release updates only the title-bar entry: the panel opens
    /// on the user's click, never on a background check. Snapshot progress for
    /// the release therefore leaves the user's open/closed choice alone.
    pub(in crate::app) fn sync_update_panel(&mut self, cx: &mut Context<Self>) {
        let has_release = self.update_snapshot.state.release().is_some();
        let has_app_surface = has_release && self.update_surfaces_enabled();
        let has_agent_surface = self.agent_update_entry_visible();
        if !has_app_surface && !has_agent_surface && self.update_panel_open {
            self.update_panel_open = false;
            cx.notify();
        }
        if !has_release {
            self.update_auto_download_version = None;
        }
    }

    /// Start the download as soon as a release is found when the user asked
    /// for automatic updates. The service coalesces duplicate downloads; the
    /// recorded version keeps one release from requesting repeatedly.
    pub(in crate::app) fn maybe_auto_download(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.desktop_behavior.auto_update {
            return;
        }
        let UpdateState::Available { release } = &self.update_snapshot.state else {
            return;
        };
        let version = release.version.to_string();
        if self.update_auto_download_version.as_deref() == Some(version.as_str()) {
            return;
        }
        self.update_auto_download_version = Some(version);
        self.request_update_download(cx);
    }

    pub(in crate::app) fn reconcile_external_upgrade(&mut self) {
        if let Some(runtime) = self.runtime.as_ref() {
            runtime.app_update().reconcile_external_upgrade();
        }
    }

    pub(in crate::app) fn set_update_panel_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            self.reconcile_external_upgrade();
        } else if let Some(runtime) = self.local_authority() {
            runtime.agent_updates().dismiss_completed();
        }
        if self.update_panel_open == open {
            return;
        }
        self.update_panel_open = open;
        cx.notify();
    }

    pub(in crate::app) fn request_update_check(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            runtime.app_update().check(CheckReason::Manual).await
        });
        self.update_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.update_action_task = None;
                    if let Err(error) = outcome {
                        this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "Update check task stopped unexpectedly: {error}"
                            )),
                            cx,
                        );
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn request_update_download(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { runtime.app_update().download().await });
        self.update_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.update_action_task = None;
                    if let Err(error) = outcome {
                        this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "Update download task stopped unexpectedly: {error}"
                            )),
                            cx,
                        );
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn request_update_install(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            maybe_backup_before_nightly_install(&runtime);
            runtime.app_update().install().await
        });
        self.update_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.update_action_task = None;
                    if let Err(error) = outcome {
                        this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "Update install task stopped unexpectedly: {error}"
                            )),
                            cx,
                        );
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Install the staged update and restart when the platform requires it.
    ///
    /// System installers keep running after they are opened, so only a
    /// self-replacing package turns into a restart; the panel's label promises
    /// both, and this is where the two platform paths diverge.
    pub(in crate::app) fn install_update_and_restart(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            maybe_backup_before_nightly_install(&runtime);
            let service = runtime.app_update();
            let snapshot = service.install().await?;
            if matches!(snapshot.state, UpdateState::RestartRequired { .. }) {
                service.restart()?;
                Ok::<bool, AppUpdateError>(true)
            } else {
                Ok::<bool, AppUpdateError>(false)
            }
        });
        self.update_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.update_action_task = None;
                    match outcome {
                        Ok(Ok(restarted)) => {
                            if restarted {
                                cx.quit();
                            }
                        }
                        Ok(Err(error)) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "{}: {}",
                                error.code, error.message
                            )),
                            cx,
                        ),
                        Err(error) => this.queue_settings_operation_notice(
                            SettingsOperationNotice::error(format!(
                                "Update install task stopped unexpectedly: {error}"
                            )),
                            cx,
                        ),
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn restart_after_update(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        match runtime.app_update().restart() {
            Ok(()) => cx.quit(),
            Err(error) => {
                self.queue_settings_operation_notice(
                    SettingsOperationNotice::error(format!("{}: {}", error.code, error.message)),
                    cx,
                );
            }
        }
    }

    pub(in crate::app) fn attach_event_stream(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        cx: &mut Context<Self>,
    ) {
        let mut events = runtime.subscribe();
        let (signal_tx, mut signal_rx) = mpsc::channel(RUNTIME_UI_SIGNAL_QUEUE_CAPACITY);
        let agent_streaming_surface_visible = self.agent_streaming_surface_visible.clone();
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            while let Ok(mut event) = events.recv().await {
                if !agent_streaming_surface_visible.load(Ordering::Acquire)
                    && matches!(&event, DesktopEvent::Timeline(event) if timeline_live_event_is_streaming_only(event))
                {
                    continue;
                }
                if let (DesktopEvent::Timeline(timeline_event), Some(bucket)) =
                    (&mut event, clipboard_bucket.as_ref())
                    && timeline_item_has_data_image_attachment(&timeline_event.item)
                {
                    let bucket = bucket.clone();
                    let mut item = timeline_event.item.clone();
                    if let Ok(materialized) = tokio::task::spawn_blocking(move || {
                        materialize_timeline_item_images(&mut item, Some(&bucket));
                        item
                    })
                    .await
                    {
                        timeline_event.item = materialized;
                    }
                }
                let shutdown = matches!(&event, DesktopEvent::Shutdown);
                let signal = if shutdown {
                    RuntimeUiSignal::Shutdown
                } else {
                    RuntimeUiSignal::Event(Box::new(event))
                };
                if signal_tx.send(signal).await.is_err() || shutdown {
                    break;
                }
            }
        });
        self.event_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(signal) = signal_rx.recv().await {
                    let mut signals = vec![signal];
                    if !matches!(signals.first(), Some(RuntimeUiSignal::Shutdown)) {
                        cx.background_executor()
                            .timer(runtime_ui_coalesce_delay(signals.first()))
                            .await;
                    }
                    while signals.len() < RUNTIME_UI_SIGNAL_BATCH_LIMIT {
                        match signal_rx.try_recv() {
                            Ok(signal) => signals.push(signal),
                            Err(_) => break,
                        }
                    }
                    let stop = signals
                        .iter()
                        .any(|signal| matches!(signal, RuntimeUiSignal::Shutdown));
                    let stopped = entity.update(cx, |this, cx| {
                        let repaint = this.apply_runtime_ui_signals(signals, cx);
                        this.apply_runtime_ui_repaint(repaint, cx);
                        repaint.dirty
                    });
                    if stop || stopped.is_err() {
                        break;
                    }
                }
                drop(signal_rx);
                let _ = runner.await;
            },
        ));
    }

    pub(in crate::app) fn toggle_runtime_manager(&mut self, cx: &mut Context<Self>) {
        if self.runtime_manager_open {
            self.close_runtime_manager(cx);
        } else {
            self.open_runtime_manager(cx);
        }
    }

    /// Opens the manager at its list stage.
    ///
    /// Both ways in — the title bar's popover and the keyboard command — land
    /// here, because they open the same panel and a reader should not be able to
    /// tell which one they used. The note line is dropped only when no switch
    /// is running: a stale note from a finished action must not greet the next
    /// reader, while "Connecting…" describes work still in flight and has to
    /// survive the panel being opened to watch it.
    pub(in crate::app) fn open_runtime_manager(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.workbench.sidebar_visible {
            self.ui_state.workbench.sidebar_visible = true;
        }
        self.runtime_manager_closing_since = None;
        self.runtime_manager_open = true;
        self.runtime_manager_stage = RuntimeManagerStage::List;
        self.runtime_manager_target = None;
        if self.runtime_switch_pending.is_none() {
            self.runtime_note = None;
        }
        cx.notify();
    }

    /// Opens the capability panel for one session.
    ///
    /// The panel is read-only, so opening only has to record which session it
    /// describes and mount its body.
    pub(in crate::app) fn open_session_capabilities(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self.session_capabilities_session.as_ref() != Some(&session_id) {
            self.session_capabilities_session = Some(session_id);
        }
        self.session_capabilities_open = true;
        cx.notify();
    }

    /// Closes the capability panel and forgets which session it described.
    ///
    /// `Popover` keeps its child built and only paints it while open, so there
    /// is no closing frame to keep alive; the session id is dropped with the
    /// panel so a later reopen never borrows a stale answer.
    pub(in crate::app) fn close_session_capabilities(&mut self, cx: &mut Context<Self>) {
        if !self.session_capabilities_open {
            return;
        }
        self.session_capabilities_open = false;
        self.session_capabilities_session = None;
        cx.notify();
    }

    /// Drops every transient inline form or confirmation owned by the detail
    /// stage so switching modes, stepping back, or closing the popover never
    /// leaves two editors stacked or a stale scan running.
    pub(in crate::app) fn clear_runtime_detail_modes(&mut self) {
        self.runtime_edit.pending = None;
        self.runtime_edit.advanced_expanded = false;
        self.runtime_edit.error = None;
        self.runtime_edit.homes.clear();
        self.runtime_edit.homes_error = None;
        self.runtime_edit.homes_scanning = false;
        self.runtime_edit.homes_task = None;
    }

    /// Starts the instance switcher popover's exit motion and unmounts it once
    /// the timeline elapses. Falls back to immediate close under reduced motion.
    pub(in crate::app) fn begin_runtime_manager_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.runtime_manager_open || self.runtime_manager_closing_since.is_some() {
            return;
        }
        if motion::reduced_motion(cx) {
            self.close_runtime_manager(cx);
            return;
        }
        self.runtime_manager_closing_since = Some(Instant::now());
        cx.notify();
        let exit_duration = motion::MENU_OUT.total().mul_f32(motion::speed_scale());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(exit_duration).await;
            let _ = this.update(cx, |this, cx| {
                this.finish_runtime_manager_close(cx);
            });
        })
        .detach();
    }

    /// Completes an animated close once the exit timer expires. If the user
    /// reopened the panel before the timer fired, `runtime_manager_closing_since`
    /// has already been cleared and this call safely no-ops.
    pub(in crate::app) fn finish_runtime_manager_close(&mut self, cx: &mut Context<Self>) {
        if self.runtime_manager_closing_since.take().is_none() {
            return;
        }
        self.close_runtime_manager(cx);
    }

    /// Closes the panel and drops every transient stage it owns, so reopening
    /// never lands in a half-finished rename or a stale removal confirmation.
    pub(in crate::app) fn close_runtime_manager(&mut self, cx: &mut Context<Self>) {
        self.runtime_manager_closing_since = None;
        self.runtime_manager_open = false;
        self.runtime_manager_stage = RuntimeManagerStage::List;
        self.runtime_manager_target = None;
        self.clear_runtime_detail_modes();
        if let Some(host) = self.runtime_manager_nsh.take() {
            host.view.read(cx).stop();
        }
        cx.notify();
    }

    pub(in crate::app) fn open_runtime_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.runtime_manager_stage = RuntimeManagerStage::Detail;
        self.clear_runtime_detail_modes();
        self.runtime_manager_target = Some(id);
        cx.notify();
    }

    /// The panel's add action: remote instances are paired in Settings, so the
    /// panel closes and hands the operator to that page rather than keeping a
    /// second pairing form of its own.
    pub(in crate::app) fn open_remote_instances_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_runtime_manager(cx);
        self.open_settings_section(SettingsSection::Connections, window, cx);
    }

    /// Escape walks back one stage at a time: an editor closes first, then a
    /// detail stage, and only then the panel.
    pub(in crate::app) fn runtime_manager_dismiss_one_level(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime_edit.pending.is_some() {
            self.clear_runtime_detail_modes();
            cx.notify();
        } else if self.runtime_manager_stage != RuntimeManagerStage::List {
            self.runtime_manager_stage = RuntimeManagerStage::List;
            self.runtime_manager_target = None;
            self.clear_runtime_detail_modes();
            cx.notify();
        } else {
            self.begin_runtime_manager_close(window, cx);
        }
    }

    pub(in crate::app) fn open_ssh_profile_edit(
        &mut self,
        profile: &SshConnectionProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_runtime_detail_modes();
        self.runtime_edit.pending = Some(profile.id.clone());
        self.runtime_edit.advanced_expanded =
            profile.ssh_client_path.is_some() || profile.ssh_config_path.is_some();
        let values = [
            (&self.runtime_edit.name_input, profile.display_name.clone()),
            (
                &self.runtime_edit.client_input,
                profile
                    .ssh_client_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
            ),
            (
                &self.runtime_edit.config_input,
                profile
                    .ssh_config_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
            ),
            (
                &self.runtime_edit.local_port_input,
                profile.local_tunnel_port.to_string(),
            ),
            (
                &self.runtime_edit.home_input,
                profile.runtime_home.clone().unwrap_or_default(),
            ),
        ];
        for (input, value) in values {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        let workspace_roots = profile.workspace_roots.join("\n");
        self.runtime_edit
            .workspaces_input
            .update(cx, |input, cx| input.set_value(workspace_roots, window, cx));
        self.runtime_edit
            .name_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Opens the unified modal dialog for editing an SSH connection profile.
    ///
    /// Shared by both the top runtime switcher popover and the Connections page
    /// in Settings so multi-field editing always gets a spacious, structured
    /// modal instead of cramming six inputs into the 360px switcher popover.
    pub(in crate::app) fn open_ssh_profile_edit_dialog(
        &mut self,
        profile: &SshConnectionProfile,
        settings_view: Option<WeakEntity<FoundationSettings>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Dismiss the popover before opening the dialog so overlays never stack.
        self.close_runtime_manager(cx);
        self.open_ssh_profile_edit(profile, window, cx);

        let name = self.runtime_edit.name_input.clone();
        let client = self.runtime_edit.client_input.clone();
        let config = self.runtime_edit.config_input.clone();
        let workspaces = self.runtime_edit.workspaces_input.clone();
        let local_port = self.runtime_edit.local_port_input.clone();
        let home = self.runtime_edit.home_input.clone();
        let endpoint = ssh_profile_endpoint_label(profile, None);
        let managed_home = format!("{}/home", profile.remote_install_root.trim_end_matches('/'));
        let is_bound = profile.registered_runtime_id.is_some();
        let current_port = profile.local_tunnel_port;
        let workbench = cx.weak_entity();

        window.open_dialog(cx, move |dialog, _, cx| {
            let workbench_for_scan = workbench.clone();
            let workbench_for_toggle = workbench.clone();
            let workbench_for_save = workbench.clone();
            let workbench_for_close = workbench.clone();
            let settings_for_save = settings_view.clone();

            let (error, homes, scanning, homes_error, advanced_expanded) = workbench
                .read_with(cx, |this, _| {
                    (
                        this.runtime_edit.error.clone(),
                        this.runtime_edit.homes.clone(),
                        this.runtime_edit.homes_scanning,
                        this.runtime_edit.homes_error.clone(),
                        this.runtime_edit.advanced_expanded,
                    )
                })
                .unwrap_or((None, Vec::new(), false, None, false));

            let current_home = home.read(cx).value().trim().to_string();
            let clear_home = home.clone();
            let mono_font = cx.theme().mono_font_family.clone();

            let host_pill = h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .rounded(cx.theme().radius)
                .bg(cx.theme().secondary.opacity(0.55))
                .border_1()
                .border_color(cx.theme().border.opacity(0.60))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(cx.theme().background)
                                .border_1()
                                .border_color(cx.theme().border.opacity(0.70))
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child("SSH"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono_font.clone())
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(endpoint.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .size(px(6.0))
                                .rounded_full_style(cx)
                                .bg(if is_bound {
                                    cx.theme().success
                                } else {
                                    cx.theme().muted_foreground
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(if is_bound {
                                    locale::text("Paired", "已配对", "已配對")
                                } else {
                                    locale::text("Not paired", "未配对", "未配對")
                                }),
                        ),
                );

            let mut data_section = v_flex()
                .w_full()
                .gap_2()
                .p_3()
                .rounded(cx.theme().radius)
                .bg(cx.theme().secondary.opacity(0.32))
                .border_1()
                .border_color(cx.theme().border.opacity(0.60))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "Runtime data directory",
                                    "运行时数据目录",
                                    "執行階段資料目錄",
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("runtime-edit-home-scan")
                                        .xsmall()
                                        .secondary()
                                        .label(if scanning {
                                            locale::text("Scanning…", "正在检测…", "正在偵測…")
                                        } else {
                                            locale::text(
                                                "Detect existing data",
                                                "检测已有数据",
                                                "偵測現有資料",
                                            )
                                        })
                                        .disabled(scanning)
                                        .on_click(move |_, _, cx| {
                                            let _ = workbench_for_scan
                                                .update(cx, |this, cx| this.scan_ssh_profile_homes(cx));
                                        }),
                                )
                                .child(
                                    Button::new("runtime-edit-home-clear")
                                        .xsmall()
                                        .secondary()
                                        .label(locale::text(
                                            "Independent data",
                                            "使用独立数据",
                                            "使用獨立資料",
                                        ))
                                        .disabled(current_home.is_empty())
                                        .on_click(move |_, window, cx| {
                                            // `InputState::set_value` notifies `home`, which this
                                            // `open_dialog` builder reads directly so `WindowState`
                                            // re-renders without invalidating cached subtrees via
                                            // `window.refresh()`.
                                            clear_home.update(cx, |input, cx| {
                                                input.set_value("", window, cx)
                                            });
                                        }),
                                ),
                        ),
                )
                .child(Input::new(&home).small())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(locale::text(
                            "Leave empty to use an isolated directory. Choosing an existing host directory reuses its sessions and Agents, and reconnects automatically after saving.",
                            "留空则使用此连接的独立目录。选用主机已有目录可复用其中的会话与 Agent，保存后将自动重新连接。",
                            "留空則使用此連線的獨立目錄。選用主機現有目錄可沿用其中的工作階段與 Agent，儲存後將自動重新連線。",
                        )),
                );

            if !homes.is_empty() {
                let effective_current_home = if current_home.is_empty() {
                    managed_home.as_str()
                } else {
                    current_home.as_str()
                };
                let candidate_rows = homes.into_iter().enumerate().map(|(index, candidate)| {
                    let (english, chinese, traditional) = runtime_home_kind_labels(candidate.kind);
                    let is_selected = crate::ssh_connection::supervisor::homes_equal(
                        effective_current_home,
                        &candidate.path,
                    );
                    let adoptable = candidate.adoptable();
                    let cooperative_busy = candidate.is_cooperative_busy();
                    let status_label = if is_selected {
                        locale::text("Selected", "已选择", "已選擇")
                    } else if cooperative_busy {
                        match candidate.owner_kind.as_deref() {
                            Some("desktop") => {
                                locale::text("Desktop running", "桌面端运行中", "桌面端執行中")
                            }
                            Some("server") => {
                                locale::text("Server running", "后台服务运行中", "背景服務執行中")
                            }
                            Some("tui") => {
                                locale::text("TUI running", "TUI 运行中", "TUI 執行中")
                            }
                            _ => locale::text("Running · switchable", "运行中 · 可切换", "執行中 · 可切換"),
                        }
                    } else if adoptable {
                        locale::text("Use", "选用", "選用")
                    } else if candidate.has_database {
                        locale::text("In use", "正在使用", "使用中")
                    } else {
                        locale::text("No data", "无数据", "無資料")
                    };
                    let status_color = if is_selected {
                        cx.theme().foreground
                    } else if cooperative_busy {
                        cx.theme().warning
                    } else if adoptable {
                        cx.theme().success
                    } else {
                        cx.theme().muted_foreground
                    };
                    let candidate_surface = ButtonCustomVariant::new(cx)
                        .color(if is_selected {
                            cx.theme().secondary_active
                        } else {
                            cx.theme().background.opacity(0.75)
                        })
                        .foreground(cx.theme().foreground)
                        .hover(cx.theme().list_hover)
                        .active(cx.theme().secondary_active);
                    let path_for_click = candidate.path.clone();
                    let path_for_tooltip = candidate.path.clone();
                    let home_input = home.clone();

                    Button::new(SharedString::from(format!("runtime-edit-home-{index}")))
                        .w_full()
                        .h_auto()
                        .px_2p5()
                        .py_1p5()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(if is_selected {
                            cx.theme().foreground.opacity(0.35)
                        } else {
                            cx.theme().border.opacity(0.65)
                        })
                        .custom(candidate_surface)
                        .disabled(!adoptable)
                        .tooltip(path_for_tooltip)
                        .child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .text_color(if adoptable || is_selected {
                                                    cx.theme().foreground
                                                } else {
                                                    cx.theme().muted_foreground
                                                })
                                                .child(locale::text(english, chinese, traditional)),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(cx.theme().secondary)
                                                .text_xs()
                                                .text_color(status_color)
                                                .child(status_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(mono_font.clone())
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(candidate.path),
                                ),
                        )
                        .on_click(move |_, window, cx| {
                            home_input.update(cx, |input, cx| {
                                input.set_value(path_for_click.clone(), window, cx)
                            });
                        })
                        .into_any_element()
                });
                data_section = data_section.child(
                    v_flex()
                        .id("runtime-edit-homes-list")
                        .w_full()
                        .gap_1p5()
                        .max_h(px(164.0))
                        .overflow_y_scroll()
                        .children(candidate_rows),
                );
            }

            if let Some(scan_error) = homes_error {
                data_section = data_section.child(
                    div()
                        .text_xs()
                        .whitespace_normal()
                        .text_color(cx.theme().danger)
                        .child(scan_error),
                );
            }

            let advanced_summary = format!(
                "{} :{current_port}",
                locale::text("Local port", "本地端口", "本機連接埠")
            );
            let advanced_toggle = Button::new("runtime-edit-advanced-toggle")
                .w_full()
                .small()
                .ghost()
                .px_1()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Icon::new(if advanced_expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .size(px(13.0))
                                    .text_color(cx.theme().muted_foreground),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text(
                                            "Advanced SSH options",
                                            "高级 SSH 选项",
                                            "進階 SSH 選項",
                                        )),
                                ),
                        )
                        .when(!advanced_expanded, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .text_color(cx.theme().muted_foreground)
                                    .child(advanced_summary),
                            )
                        }),
                )
                .on_click(move |_, _, cx| {
                    let _ = workbench_for_toggle.update(cx, |this, cx| {
                        this.runtime_edit.advanced_expanded = !this.runtime_edit.advanced_expanded;
                        cx.notify();
                    });
                });

            let mut advanced_section = v_flex().w_full().gap_1p5().child(advanced_toggle);
            if advanced_expanded {
                advanced_section = advanced_section.child(
                    v_flex()
                        .w_full()
                        .gap_2p5()
                        .p_3()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().secondary.opacity(0.24))
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.55))
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2p5()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(locale::text(
                                                    "SSH client path",
                                                    "SSH 客户端路径",
                                                    "SSH 用戶端路徑",
                                                )),
                                        )
                                        .child(Input::new(&client).small()),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(locale::text(
                                                    "SSH config path",
                                                    "SSH 配置路径",
                                                    "SSH 設定路徑",
                                                )),
                                        )
                                        .child(Input::new(&config).small()),
                                ),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text(
                                            "Local tunnel port",
                                            "本地隧道端口",
                                            "本機通道連接埠",
                                        )),
                                )
                                .child(Input::new(&local_port).small().disabled(is_bound))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .whitespace_normal()
                                        .child(if is_bound {
                                            locale::text(
                                                "Port is locked while this connection is paired. Remove and re-add the instance to change it.",
                                                "当前连接已配对运行时，端口不可修改；如需变更请移除后重新添加。",
                                                "目前連線已配對執行階段，連接埠無法修改；如需變更請移除後重新新增。",
                                            )
                                        } else {
                                            locale::text(
                                                "Local TCP port forwarded to the remote runtime (1–65535).",
                                                "转发到远端运行时的本地端口（1–65535）。",
                                                "轉發至遠端執行階段的本機連接埠（1–65535）。",
                                            )
                                        }),
                                ),
                        ),
                );
            }

            let body = v_flex()
                .w_full()
                .gap_3()
                .child(host_pill)
                .when_some(error, |this, error| {
                    this.child(
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().danger.opacity(0.45))
                            .bg(cx.theme().danger.opacity(0.08))
                            .text_xs()
                            .whitespace_normal()
                            .text_color(cx.theme().danger)
                            .child(error),
                    )
                })
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text("Display name", "显示名称", "顯示名稱")),
                        )
                        .child(Input::new(&name).small()),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text(
                                    "Workspace roots",
                                    "工作区根目录",
                                    "工作區根目錄",
                                )),
                        )
                        .child(Textarea::new(&workspaces).small().w_full().h(px(68.0)))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "One remote directory path per line.",
                                    "每行填写一个远端工作区绝对路径。",
                                    "每行填寫一個遠端工作區絕對路徑。",
                                )),
                        ),
                )
                .child(data_section)
                .child(advanced_section);

            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(locale::text(
                    "Edit SSH connection",
                    "编辑 SSH 连接",
                    "編輯 SSH 連線",
                ))
                .w(px(520.0))
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("runtime-edit-cancel")
                                    .secondary()
                                    .label(locale::text("Cancel", "取消", "取消")),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("runtime-edit-save")
                                    .primary()
                                    .label(locale::text("Save", "保存", "儲存")),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let saved = workbench_for_save
                        .update(cx, |workbench, cx| {
                            workbench.save_ssh_profile_edit(cx);
                            let saved = workbench.runtime_edit.pending.is_none();
                            if !saved {
                                cx.notify();
                            }
                            saved
                        })
                        .unwrap_or(false);
                    if saved
                        && let Some(settings) = settings_for_save.as_ref()
                    {
                        let _ = settings.update(cx, |this, cx| {
                            this.reload_connections_profiles();
                            cx.notify();
                        });
                    }
                    saved
                })
                .on_close(move |_, _, cx| {
                    let _ = workbench_for_close.update(cx, |workbench, cx| {
                        workbench.clear_runtime_detail_modes();
                        cx.notify();
                    });
                })
        });
    }

    /// Lists the Vibex data directories that already exist on the host.
    ///
    /// The scan is an SSH round trip, so it runs off the UI thread and lands as
    /// candidates the dialog renders. Its failure stays in the dialog body: the
    /// reader asked a question about this host and is still looking at it.
    pub(in crate::app) fn scan_ssh_profile_homes(&mut self, cx: &mut Context<Self>) {
        if self.runtime_edit.homes_scanning {
            return;
        }
        let Some(profile_id) = self.runtime_edit.pending.clone() else {
            return;
        };
        if self.config.is_none() {
            self.runtime_edit.homes_error = Some(
                locale::text(
                    "The runtime configuration is unavailable.",
                    "运行时配置不可用。",
                    "執行階段設定無法使用。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        self.reload_ssh_profiles();
        let Some(profile) = self
            .ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
        else {
            self.runtime_edit.homes_error = Some("the SSH profile was not found".to_string());
            cx.notify();
            return;
        };
        self.runtime_edit.homes_scanning = true;
        self.runtime_edit.homes_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let program = profile
                .ssh_client_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("ssh"));
            let destination = profile.ssh_destination();
            let command = SshCommand::for_destination(
                program,
                &destination,
                profile.ssh_config_path.as_deref(),
            )
            .map_err(|error| format!("{}: {}", error.code, error.message))?
            .with_managed_control_master();
            crate::ssh_connection::homes::scan(&command, &profile.remote_install_root)
                .map_err(|error| error.to_string())
        });
        self.runtime_edit.homes_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.runtime_edit.homes_scanning = false;
                    match result {
                        Ok(Ok(homes)) => {
                            this.runtime_edit.homes = homes;
                            this.runtime_edit.homes_error = None;
                        }
                        Ok(Err(error)) => this.runtime_edit.homes_error = Some(error),
                        Err(_) => {
                            this.runtime_edit.homes_error =
                                Some("the data directory scan stopped unexpectedly".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(in crate::app) fn save_ssh_profile_edit(&mut self, cx: &mut Context<Self>) {
        let Some(profile_id) = self.runtime_edit.pending.clone() else {
            return;
        };
        let Some(config) = self.config.as_ref() else {
            self.runtime_edit.error = Some("the runtime configuration is unavailable".to_string());
            cx.notify();
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            self.runtime_edit.error = Some("the SSH profile store could not be read".to_string());
            cx.notify();
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            self.runtime_edit.error = Some("the SSH profile was not found".to_string());
            cx.notify();
            return;
        };
        let display_name = self
            .runtime_edit
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let client = self
            .runtime_edit
            .client_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let config_path = self
            .runtime_edit
            .config_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let workspaces = self
            .runtime_edit
            .workspaces_input
            .read(cx)
            .value()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        let port = self
            .runtime_edit
            .local_port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or(0);
        let runtime_home = self
            .runtime_edit
            .home_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let runtime_home = (!runtime_home.is_empty()).then_some(runtime_home);
        if display_name.is_empty() {
            self.runtime_edit.error = Some(
                locale::text(
                    "Display name cannot be empty.",
                    "显示名称不能为空。",
                    "顯示名稱不能為空。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        if workspaces.is_empty() {
            self.runtime_edit.error = Some(
                locale::text(
                    "At least one workspace root is required.",
                    "请至少填写一个工作区根目录。",
                    "請至少填寫一個工作區根目錄。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        if port == 0 {
            self.runtime_edit.error = Some(
                locale::text(
                    "Enter a valid local tunnel port between 1 and 65535.",
                    "请输入 1 到 65535 之间的有效本地隧道端口。",
                    "請輸入 1 到 65535 之間的有效本機通道連接埠。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        if port != profile.local_tunnel_port && profile.registered_runtime_id.is_some() {
            self.runtime_edit.error = Some(
                locale::text(
                    "The local tunnel port cannot change while this connection is paired; remove and re-add it.",
                    "当前连接已配对运行时，本地隧道端口不可修改；如需变更请移除后重新添加。",
                    "目前連線已配對執行階段，本機通道連接埠無法修改；如需變更請移除後重新新增。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let previous_name = profile.display_name.trim().to_string();
        let previous_home_path = profile.runtime_home_path();
        let runtime_id = profile.registered_runtime_id.clone();
        let had_previous_connection = runtime_id.is_some()
            || profile.last_connected_at_ms.is_some()
            || self.ssh_data_dir_reconnects.contains_key(&profile_id)
            || self
                .ssh_provisioning_snapshot
                .as_ref()
                .is_some_and(|snap| snap.profile_id == profile_id);
        profile.display_name = display_name.clone();
        profile.ssh_client_path = (!client.is_empty()).then(|| PathBuf::from(client));
        profile.ssh_config_path = (!config_path.is_empty()).then(|| PathBuf::from(config_path));
        profile.workspace_roots = workspaces;
        profile.local_tunnel_port = port;
        profile.runtime_home = runtime_home;
        let new_home_path = profile.runtime_home_path();
        let adopted_home_changed =
            !crate::ssh_connection::supervisor::homes_equal(&previous_home_path, &new_home_path);
        if adopted_home_changed {
            // A different data directory can have a different lock owner, so
            // reset any policy remembered for the previous home.
            profile.home_conflict_policy = RemoteHomeConflictPolicy::Ask;
        }
        if let Err(error) = profile.validate() {
            self.runtime_edit.error = Some(format!("{}: {}", error.code, error.message));
            cx.notify();
            return;
        }
        // The runtime identity lives in the database the home holds, so another
        // directory is another server. Drop the old binding and immediately
        // re-provision against the newly selected home so the instance stays
        // visible in the switcher and reconnects without a trip to Settings.
        let should_auto_reconnect = adopted_home_changed && had_previous_connection;
        let mut disconnect_previous: Option<(
            String,
            SshConnectionProfile,
            SshDataDirReconnectState,
        )> = None;
        if adopted_home_changed && let Some(previous) = runtime_id.as_deref() {
            let profile_snapshot = profile.clone();
            let previous_auto_connect = self
                .runtime_registry
                .remote(previous)
                .map(|runtime| runtime.auto_connect);
            let restore_single_scope = matches!(
                &self.ui_state.sidebar.runtime_scope,
                SidebarRuntimeScope::Single { runtime_id: scope_id } if scope_id == previous
            );
            let restore_selected_tab =
                self.sidebar_multi_instance_selected_tab_id.as_deref() == Some(previous);
            profile.registered_runtime_id = None;
            disconnect_previous = Some((
                previous.to_string(),
                profile_snapshot,
                SshDataDirReconnectState {
                    previous_runtime_id: Some(previous.to_string()),
                    previous_auto_connect,
                    restore_single_scope,
                    restore_selected_tab,
                    last_error: None,
                    pending_home_conflict: None,
                },
            ));
        }
        let active = profile.registered_runtime_id.as_deref()
            == Some(self.runtime_registry.active_runtime_id());
        if let Err(error) = store.save(&profiles) {
            self.runtime_edit.error = Some(format!("{}: {}", error.code, error.message));
            cx.notify();
            return;
        }
        self.ssh_profiles = profiles;
        let mut pending_reconnect_state = None;
        if let Some((previous, profile_snapshot, reconnect_state)) = disconnect_previous {
            self.teardown_runtime_for_ssh_data_dir_switch(&previous, &profile_snapshot, cx);
            pending_reconnect_state = Some(reconnect_state);
        }
        // The runtime row shows this connection's name while the operator has
        // not renamed the runtime itself. Keep that derived label in step with
        // an edited connection, but never overwrite an explicit rename.
        if !adopted_home_changed && let Some(runtime_id) = runtime_id.as_deref() {
            let derived = self
                .runtime_registry
                .remote(runtime_id)
                .is_some_and(|runtime| {
                    runtime
                        .display_name
                        .as_deref()
                        .is_none_or(|current| current == previous_name)
                });
            if derived {
                if let Some(runtime) = self.runtime_registry.remote_mut(runtime_id) {
                    runtime.display_name = Some(display_name.clone());
                }
                self.persist_runtime_registry(cx);
            }
        }
        let settings_view = self.settings_view.clone();
        settings_view.update(cx, |settings, cx| {
            settings.reload_connections_profiles();
            if should_auto_reconnect
                && settings
                    .connections_progress_dismissed
                    .as_ref()
                    .is_some_and(|(id, _)| id == &profile_id)
            {
                settings.connections_progress_dismissed = None;
            }
            cx.notify();
        });
        self.runtime_edit.pending = None;
        self.runtime_edit.error = None;
        if should_auto_reconnect {
            let next_state = pending_reconnect_state.unwrap_or_else(|| {
                self.ssh_data_dir_reconnects
                    .get(&profile_id)
                    .cloned()
                    .map(|mut existing| {
                        existing.last_error = None;
                        existing.pending_home_conflict = None;
                        existing
                    })
                    .unwrap_or(SshDataDirReconnectState {
                        previous_runtime_id: None,
                        previous_auto_connect: None,
                        restore_single_scope: false,
                        restore_selected_tab: false,
                        last_error: None,
                        pending_home_conflict: None,
                    })
            });
            self.ssh_data_dir_reconnects
                .insert(profile_id.clone(), next_state);
            let provisioning_same_profile = self.ssh_provisioning_resolving.as_deref()
                == Some(profile_id.as_str())
                || self.ssh_provisioning_snapshot.as_ref().is_some_and(|snap| {
                    snap.profile_id == profile_id && !snap.status.is_terminal()
                });
            if provisioning_same_profile {
                self.cancel_ssh_provisioning(cx);
            }
            self.start_ssh_profile_provisioning(profile_id, cx);
            let message = locale::text(
                "Data directory changed. Reconnecting…",
                "运行时数据目录已更改，正在重新连接…",
                "執行階段資料目錄已變更，正在重新連線…",
            )
            .to_string();
            self.runtime_note = Some(message.clone());
            self.queue_settings_operation_notice(SettingsOperationNotice::info(message), cx);
        } else {
            self.runtime_note = Some(if active {
                locale::text(
                    "Reconnect to apply connection changes",
                    "重新连接后生效",
                    "重新連線後生效",
                )
                .to_string()
            } else {
                locale::text("SSH connection updated", "SSH 连接已更新", "SSH 連線已更新")
                    .to_string()
            });
        }
        cx.notify();
    }

    /// Tears down the previous paired runtime and all transports/mirrors tied
    /// to it before re-provisioning the SSH profile against a new data home.
    pub(in crate::app) fn teardown_runtime_for_ssh_data_dir_switch(
        &mut self,
        previous_runtime_id: &str,
        profile_snapshot: &SshConnectionProfile,
        cx: &mut Context<Self>,
    ) {
        self.clear_pending_runtime_switch_for(previous_runtime_id);
        let was_active = self.runtime_registry.active_runtime_id() == previous_runtime_id
            || self
                .remote_client
                .as_ref()
                .is_some_and(|client| client.runtime_id == previous_runtime_id);
        if let Some(pooled_client) = self.runtime_pool.remove_runtime(previous_runtime_id) {
            gpui_tokio::Tokio::handle(cx).spawn(async move {
                let _ = pooled_client.backend.disconnect().await;
            });
        }
        if self
            .ssh_tunnel_spec
            .as_ref()
            .is_some_and(|spec| ssh_tunnel_spec_matches_profile(spec, profile_snapshot))
        {
            self.ssh_tunnel = None;
            self.ssh_tunnel_spec = None;
            self.ssh_tunnel_generation = self.ssh_tunnel_generation.wrapping_add(1);
            self.ssh_tunnel_task = None;
        }
        self.sidebar_store.remove_runtime(previous_runtime_id);
        if self.sidebar_mirrors.remove(previous_runtime_id) {
            self.schedule_sidebar_mirror_flush(cx);
        }
        self.bot_shell.runtime_mirrors.remove(previous_runtime_id);
        if self
            .bot_shell
            .pending_scoped_target
            .as_ref()
            .is_some_and(|(rt, _)| rt == previous_runtime_id)
        {
            self.bot_shell.pending_scoped_target = None;
        }
        self.config_scope.prune_removed_runtime(previous_runtime_id);
        if self.config_bound_runtime_id.as_deref() == Some(previous_runtime_id) {
            self.config_bound_runtime_id = None;
        }
        self.runtime_registry.remove(previous_runtime_id);
        self.runtime_compatibility.remove(previous_runtime_id);
        self.runtime_connect_errors.remove(previous_runtime_id);
        self.persist_runtime_registry(cx);
        if was_active {
            self.activate_local_runtime(cx);
        } else {
            self.sync_connections_live_status(cx);
        }
    }

    pub(in crate::app) fn ssh_profile_by_id(
        &self,
        profile_id: &str,
    ) -> Option<SshConnectionProfile> {
        self.ssh_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
    }

    pub(in crate::app) fn ssh_profile_for_runtime_or_pending(
        &self,
        id: &str,
    ) -> Option<SshConnectionProfile> {
        if let Some(profile_id) = parse_pending_ssh_runtime_id(id) {
            self.ssh_profile_by_id(profile_id)
        } else {
            self.ssh_profile_for_runtime(id)
        }
    }

    pub(in crate::app) fn is_ssh_profile_provisioning(&self, profile_id: &str) -> bool {
        self.ssh_provisioning_resolving.as_deref() == Some(profile_id)
            || self
                .ssh_provisioning_pending
                .iter()
                .any(|pending| pending == profile_id)
            || self
                .ssh_provisioning_snapshot
                .as_ref()
                .is_some_and(|snap| snap.profile_id == profile_id && !snap.status.is_terminal())
    }

    /// Unbound SSH profiles that stay visible in the runtime manager while
    /// reconnecting to a switched data directory or actively provisioning.
    pub(in crate::app) fn pending_ssh_runtime_profiles(&self) -> Vec<SshConnectionProfile> {
        self.ssh_profiles
            .iter()
            .filter(|profile| {
                profile.registered_runtime_id.is_none()
                    && (self.ssh_data_dir_reconnects.contains_key(&profile.id)
                        || self.is_ssh_profile_provisioning(&profile.id))
            })
            .cloned()
            .collect()
    }

    pub(in crate::app) fn pending_ssh_profile_home_locked(&self, profile_id: &str) -> bool {
        self.ssh_data_dir_reconnects
            .get(profile_id)
            .is_some_and(|state| state.pending_home_conflict.is_some())
            || self.ssh_provisioning_snapshot.as_ref().is_some_and(|snap| {
                snap.profile_id == profile_id
                    && snap.status == ProvisioningStatus::Failed
                    && snap
                        .failure
                        .as_ref()
                        .is_some_and(|failure| failure.code == "ssh_runtime_home_locked")
            })
    }

    pub(in crate::app) fn pending_ssh_profile_progress_label(
        &self,
        profile_id: &str,
    ) -> Option<String> {
        if !self.is_ssh_profile_provisioning(profile_id) {
            return None;
        }
        if let Some(snap) = self
            .ssh_provisioning_snapshot
            .as_ref()
            .filter(|snap| snap.profile_id == profile_id && !snap.status.is_terminal())
        {
            let step_index = snap.step.index() + 1;
            let total_steps = ProvisioningStep::ALL.len();
            let step_label = FoundationSettings::connection_step_label(snap.step);
            if let Some(detail) = snap
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|detail| !detail.is_empty())
            {
                return Some(format!(
                    "{step_label} ({step_index}/{total_steps}) · {detail}"
                ));
            }
            return Some(format!("{step_label} ({step_index}/{total_steps})"));
        }
        Some(
            locale::text(
                "Waiting to reconnect…",
                "正在等待重新连接…",
                "正在等待重新連線…",
            )
            .to_string(),
        )
    }

    pub(in crate::app) fn pending_ssh_profile_home_conflict_notice(
        &self,
        profile: &SshConnectionProfile,
    ) -> String {
        if profile.home_conflict_policy == RemoteHomeConflictPolicy::Ask {
            locale::text(
                "This data directory is in use by another Vibex instance on the remote host. Choose a connection mode below, or edit SSH settings to pick another directory.",
                "所选数据目录正被远端主机上的另一个 Vibex 实例占用。点击下方“选择连接方式”可附着或接管，也可编辑 SSH 连接改选其他目录。",
                "所選資料目錄正被遠端主機上的另一個 Vibex 執行個體佔用。點擊下方「選擇連線方式」可附著或接管，也可編輯 SSH 連線改選其他目錄。",
            )
            .to_string()
        } else {
            locale::text(
                "This data directory is in use on the remote host. Click Reconnect to apply the selected connection mode.",
                "所选数据目录正被远端主机上的另一个 Vibex 实例占用，点击“重新连接”即可按当前策略连接。",
                "所選資料目錄正被遠端主機上的另一個 Vibex 執行個體佔用，點擊「重新連線」即可依目前原則連線。",
            )
            .to_string()
        }
    }

    /// Reopens the cached SSH home-in-use choice dialog immediately when the
    /// operator clicks a conflicted pending SSH instance without re-running
    /// the full SSH provisioning probe.
    pub(in crate::app) fn try_open_pending_ssh_home_conflict(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(profile) = self.ssh_profile_by_id(profile_id) else {
            return false;
        };
        if profile.home_conflict_policy != RemoteHomeConflictPolicy::Ask {
            return false;
        }
        let Some((inspection, upgrade_required)) = self
            .ssh_data_dir_reconnects
            .get(profile_id)
            .and_then(|state| state.pending_home_conflict.clone())
        else {
            return false;
        };
        self.close_runtime_manager(cx);
        self.open_ssh_home_conflict_dialog(
            SshHomeConflictTarget::Provisioning {
                profile_id: profile.id,
            },
            inspection,
            upgrade_required,
            cx,
        )
    }

    pub(in crate::app) fn pending_ssh_profile_error(&self, profile_id: &str) -> Option<String> {
        if let Some(error) = self
            .ssh_data_dir_reconnects
            .get(profile_id)
            .and_then(|state| state.last_error.clone())
        {
            return Some(error);
        }
        self.ssh_provisioning_snapshot
            .as_ref()
            .filter(|snap| {
                snap.profile_id == profile_id && snap.status == ProvisioningStatus::Failed
            })
            .and_then(|snap| {
                snap.failure
                    .as_ref()
                    .map(|failure| format!("{}: {}", failure.code, failure.message))
            })
    }

    /// When a Single-scope SSH runtime disconnected to switch data directories
    /// and is actively reconnecting, returns its profile so the switcher pill
    /// keeps showing that instance as connecting instead of collapsing to Local.
    pub(in crate::app) fn active_reconnecting_single_scope_ssh_profile(
        &self,
    ) -> Option<SshConnectionProfile> {
        if !self.runtime_registry.is_local_active() || self.runtime_switch_pending.is_some() {
            return None;
        }
        self.ssh_data_dir_reconnects
            .iter()
            .find(|(profile_id, state)| {
                state.restore_single_scope && self.is_ssh_profile_provisioning(profile_id)
            })
            .and_then(|(profile_id, _)| self.ssh_profile_by_id(profile_id))
    }

    pub(in crate::app) fn rename_pending_ssh_profile(
        &mut self,
        profile_id: &str,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(config) = self.config.as_ref() else {
            return;
        };
        let store = SshProfileStore::at_home(&config.home_dir);
        let Ok(mut profiles) = store.load() else {
            return;
        };
        let Some(profile) = profiles.iter_mut().find(|profile| profile.id == profile_id) else {
            return;
        };
        profile.display_name = trimmed;
        if profile.validate().is_err() || store.save(&profiles).is_err() {
            return;
        }
        self.ssh_profiles = profiles;
        let settings_view = self.settings_view.clone();
        settings_view.update(cx, |settings, cx| {
            settings.reload_connections_profiles();
            cx.notify();
        });
        cx.notify();
    }

    pub(in crate::app) fn remove_pending_ssh_profile(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.ssh_data_dir_reconnects.remove(profile_id);
        let removed_profile = self.config.as_ref().and_then(|config| {
            let store = SshProfileStore::at_home(&config.home_dir);
            let mut profiles = store.load().ok()?;
            let index = profiles
                .iter()
                .position(|profile| profile.id == profile_id)?;
            let removed = profiles.remove(index);
            let _ = store.save(&profiles);
            Some(removed)
        });
        if let Some(profile) = removed_profile {
            self.remove_ssh_connection_runtime(profile, cx);
        } else {
            self.reload_ssh_profiles();
        }
        if self.runtime_manager_target.as_deref()
            == Some(pending_ssh_runtime_id(profile_id).as_str())
        {
            self.runtime_manager_stage = RuntimeManagerStage::List;
            self.runtime_manager_target = None;
        }
        let settings_view = self.settings_view.clone();
        settings_view.update(cx, |settings, cx| {
            settings.reload_connections_profiles();
            cx.notify();
        });
        cx.notify();
    }

    /// Applies a rename to the runtime that owns the name.
    ///
    /// A connected runtime is renamed through its authority, which publishes
    /// the new name to every client. A runtime this shell cannot reach keeps
    /// the rename locally, exactly as before, because there is nothing to
    /// propagate it to.
    pub(in crate::app) fn commit_runtime_rename(
        &mut self,
        id: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        if id == LOCAL_RUNTIME_ID {
            self.rename_local_runtime(name, cx);
            cx.notify();
            return;
        }
        let active_remote = self
            .remote_client
            .as_ref()
            .filter(|client| client.runtime_id == id)
            .map(|client| client.backend.facade().device().clone());
        if let Some(device) = active_remote {
            self.rename_remote_runtime(id, name, device, cx);
            cx.notify();
            return;
        }
        if self.runtime_registry.rename(&id, &name) {
            self.persist_runtime_registry(cx);
        }
        cx.notify();
    }

    /// Renames the embedded runtime and keeps its list label in step.
    pub(in crate::app) fn rename_local_runtime(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let remote = runtime.management().remote();
        let requested = name.trim().to_string();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { remote.rename_runtime(requested.trim()) });
        self.runtime_rename_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.runtime_rename_task = None;
                    match outcome {
                        Ok(Ok(name)) => this.local_runtime_name = Some(name),
                        Ok(Err(error)) => this.runtime_note_error = Some(error.message),
                        Err(_) => {
                            this.runtime_note_error =
                                Some("The runtime rename task failed".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Renames a remote runtime through its authority, so every client of that
    /// runtime — not only this shell — renders the new name.
    pub(in crate::app) fn rename_remote_runtime(
        &mut self,
        id: String,
        name: String,
        device: Arc<dyn vibex_backend::DeviceBackend>,
        cx: &mut Context<Self>,
    ) {
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            device
                .rename_runtime(MutationRequest::new(name.trim().to_string()))
                .await
        });
        self.runtime_rename_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.runtime_rename_task = None;
                    match outcome {
                        Ok(Ok(name)) => {
                            if let Some(runtime) = this.runtime_registry.remote_mut(&id) {
                                // An authoritative rename replaces any local
                                // pet name, because the runtime's own name is
                                // what every client of it now shows.
                                let cleared = runtime.display_name.take().is_some();
                                let named = runtime.observe_server_display_name(&name);
                                if cleared || named {
                                    this.persist_runtime_registry(cx);
                                }
                            }
                        }
                        Ok(Err(error)) => this.runtime_note_error = Some(error.message),
                        Err(_) => {
                            this.runtime_note_error =
                                Some("The runtime rename task failed".to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// Checks a chosen WSL port before the deployment spends minutes on the
    /// artifact.
    ///
    /// The probe is the same fixed environment script the SSH path uses, run
    /// on a blocking worker because `wsl.exe` is a process call. A busy port
    /// keeps the add dialog open with the port number in the message, so the
    /// reader changes one field instead of restarting the whole flow.
    pub(in crate::app) fn check_wsl_runtime_port(
        &mut self,
        distro: String,
        port: u16,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self
            .wsl_provisioning
            .as_ref()
            .is_some_and(|snapshot| !snapshot.status.is_terminal())
        {
            self.open_wsl_progress_dialog(cx);
            return;
        }
        let check_distro = distro.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                crate::ssh_connection::wsl::probe_environment(
                    std::path::Path::new("wsl.exe"),
                    &check_distro,
                    port,
                )
                .map_err(|error| (error.code.to_string(), error.message))
            })
            .await
            .map_err(|error| {
                (
                    "wsl_port_check_task_failed".to_string(),
                    format!("the WSL port check stopped unexpectedly: {error}"),
                )
            })?
        });
        self.wsl_port_check_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    // A closed dialog, or a newer check, owns the state this
                    // result would write; dropping the stale answer is what
                    // keeps a reopened dialog from starting a deployment the
                    // reader did not ask for.
                    let (current_generation, still_open) =
                        this.settings_view.read_with(cx, |settings, _| {
                            (
                                settings.connections_wsl_check_generation,
                                settings.connections_wsl_open,
                            )
                        });
                    if current_generation != generation {
                        return;
                    }
                    match result {
                        Ok(Ok(_)) => {
                            this.settings_view.update(cx, |settings, cx| {
                                settings.connections_wsl_checking = false;
                                settings.connections_wsl_check_error = None;
                                cx.notify();
                            });
                            if still_open {
                                this.settings_view.update(cx, |settings, cx| {
                                    settings.connections_wsl_open = false;
                                    settings.connections_wsl_dialog_close_seq =
                                        settings.connections_wsl_dialog_close_seq.wrapping_add(1);
                                    cx.notify();
                                });
                                this.provision_wsl_distro(distro, port, cx);
                            }
                        }
                        Ok(Err((code, message))) => {
                            let display = if code == "wsl_port_busy" {
                                format!(
                                    "{} {port} {}",
                                    locale::text(
                                        "The WSL runtime port",
                                        "WSL 运行时端口",
                                        "WSL 執行階段連接埠",
                                    ),
                                    locale::text(
                                        "is already in use. Choose another port.",
                                        "已被占用，请换一个端口。",
                                        "已被占用，請換一個連接埠。",
                                    )
                                )
                            } else {
                                format!("{code}: {message}")
                            };
                            this.settings_view.update(cx, |settings, cx| {
                                settings.connections_wsl_checking = false;
                                settings.connections_wsl_check_error = Some(display);
                                cx.notify();
                            });
                        }
                        Err(_) => {
                            this.settings_view.update(cx, |settings, cx| {
                                settings.connections_wsl_checking = false;
                                settings.connections_wsl_check_error = Some(
                                    "wsl_port_check_task_failed: the WSL port check stopped unexpectedly"
                                        .to_string(),
                                );
                                cx.notify();
                            });
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }
}
