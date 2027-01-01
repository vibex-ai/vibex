use super::*;

impl VibexWorkbench {
    /// Keeps a failed fetch from rewriting what the reader is looking at.
    ///
    /// An explicit load owns the retry row, and so does a branch that has never
    /// produced a row — that is the only case where "nothing here" would
    /// otherwise be a lie. A background pass over rows that are already on
    /// screen drops the failure instead of alternating between a retry row and
    /// the data every few seconds.
    pub(in crate::app) fn record_delegated_page_failure(
        &mut self,
        parent: &Option<String>,
        trigger: DelegatedPageLoad,
        message: String,
    ) -> bool {
        let known_branch = parent
            .as_deref()
            .is_none_or(|parent_id| self.delegated_has_children(parent_id));
        if let Some(page) = self.delegated_pages.get_mut(parent)
            && (trigger == DelegatedPageLoad::Interactive
                || (known_branch && page.session_ids.is_empty()))
            && page.error.as_deref() != Some(message.as_str())
        {
            page.error = Some(message);
            return true;
        }
        false
    }

    pub(in crate::app) fn apply_delegated_page(
        &mut self,
        parent: Option<String>,
        more: bool,
        result: vibex_core::SessionTreePage,
        cx: &mut Context<Self>,
    ) -> bool {
        let incoming: Vec<String> = result
            .nodes
            .iter()
            .map(|node| node.session_ref.id.clone())
            .collect();
        let incoming_nodes: BTreeSet<_> = result
            .nodes
            .iter()
            .chain(&result.ancestors)
            .map(|node| node.session_ref.id.clone())
            .collect();
        let additional = |tree: &BTreeMap<String, SessionTreeNode>| {
            incoming_nodes
                .iter()
                .filter(|id| !tree.contains_key(*id))
                .count()
        };
        if self.delegated_tree.len() + additional(&self.delegated_tree) > DELEGATED_TREE_NODE_LIMIT
        {
            self.prune_delegated_cache(&parent);
            if self.delegated_tree.len() + additional(&self.delegated_tree)
                > DELEGATED_TREE_NODE_LIMIT
            {
                let message = locale::text(
                    "Collapse another branch before loading more sessions.",
                    "请先折叠其他分支，再加载更多会话。",
                    "請先摺疊其他分支，再載入更多會話。",
                )
                .to_string();
                let entry = self.delegated_pages.entry(parent).or_default();
                let changed = entry.error.as_deref() != Some(message.as_str());
                entry.error = Some(message);
                return changed;
            }
        }
        let mut page_changed = false;
        let page = self.delegated_pages.entry(parent.clone()).or_default();
        let previous_ids = page.session_ids.clone();
        let previous_cursor = page.next_cursor.clone();
        let had_error = page.error.is_some();
        let removed: Vec<_> = if more {
            Vec::new()
        } else {
            page.session_ids
                .iter()
                .filter(|id| !incoming.contains(id))
                .cloned()
                .collect()
        };
        if !more {
            page.session_ids.clear();
        }
        for id in incoming {
            if !page.session_ids.contains(&id) {
                page.session_ids.push(id);
            }
        }
        page.next_cursor = result.has_more.then_some(result.next_cursor).flatten();
        page.error = None;
        if page.session_ids != previous_ids || page.next_cursor != previous_cursor || had_error {
            page_changed = true;
        }
        let mut removed = VecDeque::from(removed);
        let mut evicted = BTreeSet::new();
        while let Some(id) = removed.pop_front() {
            if !evicted.insert(id.clone()) {
                continue;
            }
            if let Some(page) = self.delegated_pages.remove(&Some(id.clone())) {
                removed.extend(page.session_ids);
            }
            removed.extend(
                self.delegated_tree
                    .values()
                    .filter(|node| {
                        node.parent_session_ref
                            .as_ref()
                            .is_some_and(|parent| parent.id == id)
                    })
                    .map(|node| node.session_ref.id.clone()),
            );
            self.delegated_tree.remove(&id);
        }
        // Whether the ownership tree places each of the page's sessions under a
        // parent. That edge is the only honest answer to "is this session a
        // navigation row": the root list the sidebar is drawn from holds
        // exactly the sessions without one, while a session with one belongs to
        // its parent's branch and is deliberately absent from that list.
        //
        // The registry used to treat every row it had not met yet as a
        // delegated one. That hid a navigation root from the sidebar *and*
        // registered the session an announcement was about, because a tree page
        // can describe a creation the moment its row commits while the
        // announcement waits out the event batch — so the announcement looked
        // like news about a row the workbench already knew, nothing reloaded
        // the list the row was missing from, and a session created in the TUI
        // stayed invisible until some unrelated action reloaded the overview.
        let ownership: BTreeMap<String, bool> = result
            .nodes
            .iter()
            .chain(result.ancestors.iter())
            .map(|node| {
                (
                    node.session_ref.id.clone(),
                    node.parent_session_ref.is_some(),
                )
            })
            .collect();
        // This pass runs on a timer, and every pass used to invalidate the
        // sidebar projection and repaint whether or not its page had anything
        // new to say. With the poll's cadence that is a periodic rebuild of
        // every painted row — the conversation, the scroll position and the
        // selection all get re-derived from a list that did not change. The
        // pass therefore records what it actually changed and only invalidates
        // when that is non-empty; `upsert_session_snapshot` reports its own
        // row changes, so a page that describes the same sessions twice costs
        // nothing after the first.
        let mut sidebar_changed = false;
        for node in result.nodes.into_iter().chain(result.ancestors) {
            if node.parent_session_ref.is_some()
                && self
                    .sessions
                    .iter()
                    .any(|root| root.id.as_str() == node.session_ref.id)
            {
                self.sessions
                    .retain(|root| root.id.as_str() != node.session_ref.id);
                sidebar_changed = true;
            }
            if self
                .delegated_tree
                .get(&node.session_ref.id)
                .is_none_or(|existing| *existing != node)
            {
                sidebar_changed = true;
            }
            self.delegated_tree
                .insert(node.session_ref.id.clone(), node);
        }
        for session in result.registry {
            match ownership.get(session.id.as_str()) {
                // A session the page places under a parent is a delegated
                // child, and the registry is what its branch draws the row
                // from. Metadata the page did not describe carries no ownership
                // answer of its own, so it keeps the classification the
                // workbench already had rather than being read as a root.
                Some(true) | None => {
                    if !self.is_side_chat_session_id(session.id.as_str())
                        && self.registered_session(session.id.as_str()).is_none()
                        && !self.session_hidden_from_sidebar(session.id.as_str())
                    {
                        sidebar_changed = true;
                        self.delegated_sessions
                            .insert(session.id.as_str().to_string(), session.clone());
                    }
                }
                // A node the tree returned without a parent is an ownership
                // root — the same sessions the authoritative root list holds.
                // The page is not that list, so a row the workbench does not
                // have is not added from it: only the root list can tell a
                // creation another client announced from a child whose
                // ownership edge has not been committed yet. The list is marked
                // stale and the pass is woken, exactly as an announced session
                // the workbench cannot place marks it.
                Some(false) => {
                    if self.session_hidden_from_sidebar(session.id.as_str())
                        || self
                            .optimistically_removed_project_ids
                            .contains(session.project_id.as_str())
                        || !session_belongs_on_sidebar(&session)
                    {
                        // A mutation in flight or archived/deleted status took
                        // this row off the sidebar, and the overview filters it
                        // back out — not a reason to re-read anything.
                        continue;
                    }
                    // Whatever parked the snapshot — an announcement it could
                    // not place, a group that named it — the tree has answered:
                    // this session owns itself.
                    if self
                        .delegated_sessions
                        .remove(session.id.as_str())
                        .is_some()
                    {
                        page_changed = true;
                    }
                    if self.is_side_chat_session_id(session.id.as_str()) {
                        // Side-chat sessions are deliberately routed into
                        // `side_chat_sessions_by_id` rather than `self.sessions`
                        // so they stay off the main sidebar; treating their
                        // absence from `self.sessions` as stale triggers an
                        // unbounded delegated-tree -> overview -> workspace-git
                        // reload spin loop. Fall through to `upsert_session_snapshot`
                        // to keep their metadata fresh.
                    } else if !self.sessions.iter().any(|root| root.id == session.id) {
                        self.delegated_roots_dirty = true;
                        self.delegated_refresh_wake.notify_one();
                        continue;
                    }
                }
            }
            let session_id = session.id.clone();
            let previous_snapshot = self.registered_session(session_id.as_str()).cloned();
            self.upsert_session_snapshot(session);
            if self.registered_session(session_id.as_str()) != previous_snapshot.as_ref() {
                page_changed = true;
            }
        }
        if !evicted.is_empty() {
            self.prune_delegated_cache(&parent);
            sidebar_changed = true;
        }
        if sidebar_changed {
            self.invalidate_sidebar_projection_cache();
        }
        if self
            .delegated_reveal_target
            .as_ref()
            .is_some_and(|id| self.delegated_tree.contains_key(id))
            && let Some(selected) = self.delegated_reveal_target.take()
        {
            self.reveal_delegated_session(&selected, cx);
            page_changed = true;
        }
        page_changed || sidebar_changed
    }

    /// Whether a session is known to own delegated children.
    ///
    /// Only a tree node or a loaded page can answer that. A session the
    /// ownership tree has not seen used to answer "yes" on the grounds that it
    /// might, which drew a disclosure in front of every row whose branch had
    /// not been fetched yet — most of a long list, each one a toggle that
    /// expanded to nothing. A branch nobody has asked about is unknown now, and
    /// an unknown row draws no disclosure; the branch still loads when the
    /// reader arrives at one of its children, which is also what puts the
    /// toggle back on the parent's row.
    pub(in crate::app) fn delegated_has_children(&self, session_id: &str) -> bool {
        self.delegated_tree
            .get(session_id)
            .is_some_and(|node| node.child_count > 0)
            || self
                .delegated_pages
                .get(&Some(session_id.to_string()))
                .is_some_and(|page| !page.session_ids.is_empty() || page.next_cursor.is_some())
    }

    pub(in crate::app) fn delegated_branch_is_collapsed(&self, session_id: &str) -> bool {
        self.delegated_collapsed_ids.contains(session_id)
            || !self
                .delegated_pages
                .contains_key(&Some(session_id.to_string()))
    }

    /// Whether a branch is still holding back the descendants counted under it.
    ///
    /// This is the question the line beneath a session's title answers, and it
    /// is not the one the disclosure answers. The counts come from the
    /// ownership tree, which knows about work before any page asks for it, so a
    /// branch nobody fetched hides them — and so does one the reader closed,
    /// one whose page is still in flight or failed, and one whose child rows are
    /// painted by a group instead of by this branch.
    ///
    /// Asking for the page is not the same as drawing it. Selecting a row
    /// requests its branch so the row's own place in the tree is known, and a
    /// request that has not answered has revealed nothing: a branch that
    /// stopped reporting the moment it was asked about would hide exactly the
    /// session that needs the user.
    pub(in crate::app) fn delegated_branch_hides_descendants(&self, session_id: &str) -> bool {
        if self.delegated_branch_is_collapsed(session_id) {
            return true;
        }
        // The branch is open, so its children are on screen exactly when one of
        // them draws a row here.
        !self
            .delegated_children(session_id)
            .into_iter()
            .any(|node| self.delegated_child_visible_in_branch(session_id, &node.session_ref.id))
    }

    /// Opens the ancestor path of one delegated session so it is visible.
    ///
    /// It runs for an explicit locate — selecting a session from a result, the
    /// search list or a pane — where the reader asked to be taken to the row.
    /// A background delegation never calls it, so arriving work cannot pull a
    /// branch open or steal the scroll position on its own.
    pub(in crate::app) fn reveal_delegated_session(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.delegated_tree.contains_key(session_id) {
            self.delegated_reveal_target = Some(session_id.to_string());
            self.load_delegated_page(
                Some(session_id.to_string()),
                false,
                DelegatedPageLoad::Background,
                cx,
            );
            return;
        }
        let mut current = self
            .delegated_tree
            .get(session_id)
            .and_then(|node| node.parent_session_ref.as_ref())
            .map(|parent| parent.id.clone());
        let mut steps = 0;
        while let Some(id) = current {
            if steps > 32 {
                break;
            }
            steps += 1;
            if self.delegated_collapsed_ids.remove(&id) {
                self.ui_state.sidebar.collapsed_delegated_session_ids =
                    self.delegated_collapsed_ids.clone();
                self.queue_ui_state();
            }
            if !self.delegated_pages.contains_key(&Some(id.clone())) {
                self.load_delegated_page(
                    Some(id.clone()),
                    false,
                    DelegatedPageLoad::Background,
                    cx,
                );
            }
            current = self
                .delegated_tree
                .get(&id)
                .and_then(|node| node.parent_session_ref.as_ref())
                .map(|parent| parent.id.clone());
        }
    }

    /// Toggles one ownership-tree branch without touching anything else.
    pub(in crate::app) fn toggle_delegated_branch(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.delegated_branch_is_collapsed(session_id) {
            self.delegated_collapsed_ids.remove(session_id);
            if !self
                .delegated_pages
                .contains_key(&Some(session_id.to_string()))
            {
                self.load_delegated_page(
                    Some(session_id.to_string()),
                    false,
                    DelegatedPageLoad::Interactive,
                    cx,
                );
            }
        } else {
            self.delegated_collapsed_ids.insert(session_id.to_string());
        }
        self.ui_state.sidebar.collapsed_delegated_session_ids =
            self.delegated_collapsed_ids.clone();
        self.queue_ui_state();
        cx.notify();
    }

    /// Renders the delegated children of one session as an indented block.
    ///
    /// A collapsed branch still reports how much of its subtree is running or
    /// waiting, because a pending permission request must not become invisible
    /// just because the user closed the disclosure it sits under.
    pub(in crate::app) fn render_delegated_subtree(
        &mut self,
        parent_session_id: &str,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if depth > 16 {
            return Vec::new();
        }
        if self.delegated_branch_is_collapsed(parent_session_id) {
            // The branch limit can refuse the branch a reader just asked for.
            // That refusal is answered under the row that asked, where the
            // disclosure was clicked; a branch nobody asked about stays silent.
            if self.delegated_deferred_parent.as_deref() != Some(parent_session_id) {
                return Vec::new();
            }
            return self
                .render_delegated_page_action(parent_session_id, cx)
                .into_iter()
                .collect();
        }
        let children: Vec<SessionTreeNode> = self
            .delegated_children(parent_session_id)
            .into_iter()
            .cloned()
            .collect();
        let mut elements = Vec::new();
        for node in children {
            // A child that is already shown as a group member is not drawn a
            // second time under its parent: one navigation branch, one row.
            if !self.delegated_child_visible_in_branch(parent_session_id, &node.session_ref.id) {
                continue;
            }
            self.sidebar_visible_session_ids
                .push(node.session_ref.id.clone());
            let has_children = self.delegated_has_children(&node.session_ref.id);
            let collapsed = self.delegated_branch_is_collapsed(&node.session_ref.id);
            elements.push(self.render_delegated_session_row(
                &node,
                depth,
                has_children,
                collapsed,
                cx,
            ));
            if has_children && !collapsed {
                elements.extend(self.render_delegated_subtree(&node.session_ref.id, depth + 1, cx));
            }
        }
        if let Some(action) = self.render_delegated_page_action(parent_session_id, cx) {
            elements.push(action);
        }
        elements
    }

    /// The one row a branch still owes its reader.
    ///
    /// A page in flight, a page that failed, a branch with more children to
    /// read, or the refusal the branch limit produced. It is drawn inside the
    /// branch it belongs to: root pagination has no row, because the root rows
    /// are the sidebar's own session list and a footer button paging ownership
    /// metadata behind them reads as a paged list that does nothing visible
    /// when clicked.
    pub(in crate::app) fn render_delegated_page_action(
        &self,
        parent_session_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let parent = Some(parent_session_id.to_string());
        let (loading, error, more) = if self.delegated_deferred_parent == parent {
            (
                false,
                Some(
                    locale::text(
                        "Collapse another branch before loading more sessions.",
                        "请先折叠其他分支，再加载更多会话。",
                        "請先摺疊其他分支，再載入更多會話。",
                    )
                    .to_string(),
                ),
                false,
            )
        } else {
            let page = self.delegated_pages.get(&parent)?;
            if !page.loading && page.error.is_none() && page.next_cursor.is_none() {
                return None;
            }
            (page.loading, page.error.clone(), page.next_cursor.is_some())
        };
        let label = if loading {
            locale::text("Loading sessions", "正在加载会话", "正在載入會話")
        } else if error.is_some() {
            locale::text("Retry loading sessions", "重试加载会话", "重試載入會話")
        } else {
            locale::text("Load more sessions", "加载更多会话", "載入更多會話")
        };
        Some(
            v_flex()
                .gap_1()
                // The page row belongs to a branch, not to a band the user can
                // rearrange, so it claims the press the same way a child
                // session's row does and never starts the project drag.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when_some(error, |view, error| {
                    view.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(error),
                    )
                })
                .child(
                    Button::new(format!("delegated-page-{parent_session_id}"))
                        .debug_selector({
                            let id = parent_session_id.to_string();
                            move || format!("delegated-page-{id}")
                        })
                        .small()
                        .ghost()
                        .label(label)
                        .disabled(loading)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_delegated_page(
                                parent.clone(),
                                more,
                                DelegatedPageLoad::Interactive,
                                cx,
                            )
                        })),
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn delegated_child_visible_in_branch(
        &self,
        parent: &str,
        child: &str,
    ) -> bool {
        let organization = &self.ui_state.sidebar.organization;
        organization.group_of_session(child).is_none()
            || organization.group_of_session(child) == organization.group_of_session(parent)
    }

    /// Whether the sidebar paints this session under another session's row.
    ///
    /// A child session's place in the tree is its parent's branch, not a band of
    /// its own: it is not a row the user files or reorders, so it is never a
    /// drag source and never travels in a drag either — a shift range that
    /// covers it does not turn it into one.
    pub(in crate::app) fn sidebar_session_is_delegated_child(&self, session_id: &str) -> bool {
        self.delegated_tree
            .get(session_id)
            .is_some_and(|node| node.parent_session_ref.is_some())
    }

    /// Whether the toolbar filter keeps this session's row on screen.
    ///
    /// The projection already drops the rows a filter hides; this answers the
    /// same question for the one list that is drawn from the organization tree
    /// instead — a group's members — so a group cannot keep painting a member
    /// the column has filtered out.
    pub(in crate::app) fn sidebar_session_visible_under_filter(
        &self,
        session: &AgentSession,
    ) -> bool {
        let filter = self.sidebar_session_filter;
        if !filter.narrowed() {
            return true;
        }
        let state = self.sidebar_session_row_state(session);
        let runtime_id = self.active_sidebar_runtime_id();
        sidebar_session_matches_filter(
            session,
            filter,
            state,
            &self.unread_agent_completion_session_ids,
            &self.sidebar_state.pinned_ids,
            self.sidebar_session_control_kind_for_runtime(&runtime_id, &session.id),
        )
    }

    /// The member rows of one group.
    ///
    /// The rows belong to the group's own order, so they are draggable exactly
    /// like the sessions of a project band: a drop inside the group reorders it,
    /// and a drop anywhere else takes the session out of it. A member the group
    /// paints as a child session keeps its parent's place instead and is not
    /// draggable.
    pub(in crate::app) fn render_group_navigation(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        group_id: &str,
        sessions: &[AgentSession],
        reorder_enabled: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(group) = rt.org_view.organization.group(group_id) else {
            return Vec::new();
        };
        let members = group.member_session_ids.clone();
        let mut elements = Vec::new();
        // The rows a group paints, in the order it paints them. The guide
        // geometry needs to know which row is last before it draws any of them,
        // because the last row's trunk stops at its elbow instead of running on
        // to a row that is not there.
        let rows = if rt.is_focal {
            members
                .iter()
                .filter(|id| {
                    !self
                        .delegated_tree
                        .get(*id)
                        .and_then(|node| node.parent_session_ref.as_ref())
                        .is_some_and(|parent| members.contains(&parent.id))
                })
                .filter(|id| {
                    self.registered_session(id)
                        .is_some_and(|session| self.sidebar_session_visible_under_filter(session))
                })
                .cloned()
                .collect::<Vec<_>>()
        } else {
            members
                .iter()
                .filter(|id| {
                    sessions
                        .iter()
                        .any(|session| session.id.as_str() == id.as_str())
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let row_count = rows.len();
        for (index, id) in rows.iter().enumerate() {
            let Some(session) = (if rt.is_focal {
                self.registered_session(id).cloned()
            } else {
                sessions
                    .iter()
                    .find(|session| session.id.as_str() == id.as_str())
                    .cloned()
            }) else {
                continue;
            };
            if rt.is_focal {
                self.sidebar_visible_session_ids.push(id.clone());
            }
            let row = if rt.is_focal
                && let Some(node) = self
                    .delegated_tree
                    .get(id)
                    .filter(|node| node.parent_session_ref.is_some())
                    .cloned()
            {
                self.render_delegated_session_row(
                    &node,
                    0,
                    self.delegated_has_children(id),
                    self.delegated_branch_is_collapsed(id),
                    cx,
                )
            } else {
                self.render_sidebar_session(
                    rt,
                    &session,
                    session.project_id.as_str(),
                    reorder_enabled,
                    true,
                    Some(group_id),
                    self.strings(),
                    cx,
                )
            };
            // A member is a child of its group row, so it hangs off the same
            // kind of tree connector a delegated child wears under its parent:
            // a trunk down the group's indent with an elbow into the member's
            // Agent logo. The connector is painted over the indent the group
            // already reserves, so it never moves the row it belongs to.
            elements.push(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .child(row)
                    .child(sidebar_group_tree_guide(index + 1 == row_count, cx))
                    .into_any_element(),
            );
            if rt.is_focal {
                elements.extend(self.render_delegated_subtree(id, 0, cx));
            }
        }
        elements
    }

    /// The slot a session row keeps for its branch toggle, if it owns a branch.
    ///
    /// The control is mounted on every frame but painted only while the pointer
    /// is on its row, and the slot holds the toggle's width either way: the
    /// title beside it truncates once and never reflows when the pointer
    /// arrives. Collapsing a branch is not a pointer-only command — the row's
    /// left and right arrows operate the same disclosure from the keyboard.
    pub(in crate::app) fn delegated_toggle_slot(
        &mut self,
        session_id: &str,
        hover_group: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.delegated_toggle_slot_read(cx.weak_entity(), session_id, hover_group, cx)
    }

    pub(in crate::app) fn delegated_toggle_slot_read(
        &self,
        workbench: WeakEntity<Self>,
        session_id: &str,
        hover_group: &SharedString,
        cx: &App,
    ) -> Option<AnyElement> {
        if !self.delegated_has_children(session_id) {
            return None;
        }
        let collapsed = self.delegated_branch_is_collapsed(session_id);
        let branch_id = session_id.to_string();
        Some(
            div()
                .flex_none()
                .w(px(SIDEBAR_BRANCH_TOGGLE_SIZE))
                .h(px(SIDEBAR_BRANCH_TOGGLE_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .invisible()
                .group_hover(hover_group, |style| style.visible())
                .child(
                    Button::new(format!("sidebar-delegated-toggle-{branch_id}"))
                        .debug_selector({
                            let id = branch_id.clone();
                            move || format!("sidebar-delegated-toggle-{id}")
                        })
                        .xsmall()
                        .with_variant(sidebar_ghost_variant(cx))
                        .compact()
                        .w(px(SIDEBAR_BRANCH_TOGGLE_SIZE))
                        .h(px(SIDEBAR_BRANCH_TOGGLE_SIZE))
                        .icon(sidebar_icon(if collapsed {
                            "icons/vibex/chevrons-right.svg"
                        } else {
                            "icons/vibex/chevrons-down-up.svg"
                        }))
                        .tooltip(if collapsed {
                            locale::text("Show child sessions", "展开子会话", "展開子會話")
                        } else {
                            locale::text("Hide child sessions", "折叠子会话", "摺疊子會話")
                        })
                        .toggled(!collapsed)
                        .accessibility_label(if collapsed {
                            locale::text("Show child sessions", "展开子会话", "展開子會話")
                        } else {
                            locale::text("Hide child sessions", "折叠子会话", "摺疊子會話")
                        })
                        .on_click(workbench_listener(workbench, move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_delegated_branch(&branch_id, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_delegated_guides(
        &self,
        node: &SessionTreeNode,
        depth: usize,
        cx: &App,
    ) -> AnyElement {
        let mut branches = Vec::new();
        let mut current = Some(node);
        for _ in 0..=depth.min(16) {
            let Some(child) = current else {
                break;
            };
            let Some(parent) = child.parent_session_ref.as_ref() else {
                break;
            };
            let siblings = self.delegated_children(&parent.id);
            let last = siblings
                .into_iter()
                .rfind(|sibling| {
                    self.delegated_child_visible_in_branch(&parent.id, &sibling.session_ref.id)
                })
                .is_some_and(|sibling| sibling.session_ref == child.session_ref);
            branches.push(!last);
            current = self.delegated_tree.get(&parent.id);
        }
        branches.reverse();
        let last_ix = branches.len().saturating_sub(1);
        h_flex()
            .h_full()
            .flex_none()
            .items_stretch()
            .children(branches.into_iter().enumerate().map(|(ix, continues)| {
                delegated_tree_guide_line(
                    node.session_ref.id.as_str(),
                    ix,
                    continues,
                    ix == last_ix,
                    cx,
                )
            }))
            .into_any_element()
    }

    /// One row of the ownership tree.
    ///
    /// It shows who created this session, which Agent is running it, what it is
    /// working on and whether it needs the user — the four questions a collapsed
    /// team otherwise hides. The row is shaped like the session row it hangs
    /// under: the same height, logo inset, title column and status column, so a
    /// delegated session reads as the same object one level down rather than a
    /// different kind of row.
    pub(in crate::app) fn render_delegated_session_row(
        &mut self,
        node: &SessionTreeNode,
        depth: usize,
        has_children: bool,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session_id = node.session_ref.id.clone();
        let selected = self
            .selected_session_id
            .as_ref()
            .is_some_and(|selected| selected.as_str() == session_id);
        // A child row reports its own hidden branch in the same words the row
        // above it would use, and it keeps reporting while that branch holds
        // its rows back: a click asks for the page, and an answer that has not
        // landed has revealed nothing.
        let summary = if self.delegated_branch_hides_descendants(&session_id) {
            sidebar_hidden_branch_summary(
                self.resolved_locale(),
                node.active_descendants,
                node.blocked_descendants,
            )
        } else {
            None
        };
        // The row answers its session the way every other row does: the live
        // snapshot the runtime streams for the child, resolved through the row's
        // own projection, and painted by the row's own status column. The
        // ownership node supplies the branch's shape — its task phase describes
        // the delegation record, which moves when the task does and not when the
        // session does, so it never stands in for the session's state. Unread is
        // the one mark a child leaves to the row above it.
        let status_column = self.registered_session(&session_id).map(|session| {
            let display_state = self.sidebar_session_row_state(session);
            self.render_sidebar_status_column(
                SidebarSessionStatusColumn {
                    prefix: "sidebar-delegated",
                    runtime_id: None,
                    is_focal: true,
                    session_id: session_id.clone(),
                    display_state,
                    auto_continue_enabled: self.auto_continue_enabled_for(&session_id),
                    auto_continue_paused: self
                        .auto_continue_paused_session_ids
                        .contains(&session_id),
                    last_message_at_ms: session.last_message_at_ms,
                    scheduled_at_ms: self.scheduled_message_at_for_row(
                        None,
                        &session.id,
                        display_state,
                    ),
                    has_unread_completion: false,
                    pinned: self.sidebar_state.pinned_ids.contains(&session_id),
                    hover_group: None,
                },
                cx,
            )
        });
        let guides = self.render_delegated_guides(node, depth, cx);
        let hover_group: SharedString = format!("sidebar-delegated-session-{session_id}").into();
        let disclosure = self.delegated_toggle_slot(&session_id, &hover_group, cx);
        let entity = cx.weak_entity();
        let click_session = VibexSessionId::parse(session_id.clone()).ok();
        // A row carries a stable focus handle so the tree can be walked with the
        // keyboard: standard disclosure semantics, and focus is visible
        // separately from selection.
        let focus_handle = self
            .delegated_row_focus
            .borrow_mut()
            .entry(session_id.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let key_entity = entity.clone();
        let key_session = session_id.clone();
        let session_hover_key = motion::hover_key("sidebar-delegated-session", &session_id);
        let row_background = if selected {
            sidebar_selected_session_background(cx.theme().sidebar_accent, cx.theme().is_dark())
        } else {
            cx.theme().transparent
        };
        let row_foreground = if selected {
            cx.theme().sidebar_foreground
        } else {
            sidebar_unselected_session_foreground(
                cx.theme().sidebar_foreground,
                cx.theme().is_dark(),
            )
        };
        let row_hover_tone = if selected {
            row_background
        } else {
            theme::hover_wash(cx.theme().is_dark())
        };
        let row = div()
            .id(ElementId::Name(
                format!("sidebar-delegated-{session_id}").into(),
            ))
            .debug_selector({
                let selector = format!("sidebar-delegated-row-{session_id}");
                move || selector.clone()
            })
            .relative()
            .h(px(SIDEBAR_SESSION_ROW_HEIGHT))
            .min_h(px(SIDEBAR_SESSION_ROW_HEIGHT))
            .w_full()
            .min_w_0()
            .pr_2()
            .rounded(px(8.0))
            .bg(row_background)
            .text_color(row_foreground)
            .group(hover_group.clone())
            .track_focus(&focus_handle)
            .tab_index(0)
            .aria_label(
                node.task_title
                    .clone()
                    .unwrap_or_else(|| node.title.clone()),
            )
            .when(has_children, |row| row.aria_expanded(!collapsed))
            .focus_visible(|style| style.border_1().border_color(cx.theme().ring))
            .on_key_down(move |event, window, cx| {
                let key = event.keystroke.key.as_str();
                if !matches!(
                    key,
                    "left" | "right" | "up" | "down" | "home" | "end" | "enter" | "space"
                ) {
                    return;
                }
                cx.stop_propagation();
                let _ = key_entity.update(cx, |this, cx| {
                    this.delegated_tree_key(&key_session, key, window, cx);
                });
            })
            .on_hover(hover_listener(cx.entity_id(), session_hover_key.clone()))
            .map(|row| {
                let tone = hover_blend(&session_hover_key, row_background, row_hover_tone);
                row.hover(move |style| style.bg(tone))
            })
            // A child session's place in the sidebar is its parent's branch, not
            // a band of its own, so this row is not a drag source. Claiming the
            // press is what keeps the gesture from falling through to the
            // project container behind it and dragging the whole project: with
            // no pending press of its own the container never starts a drag.
            // The row's own click is unaffected — its listener is registered
            // after this one and the bubble phase runs listeners last-first.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click({
                let focus_handle = focus_handle.clone();
                let branch_toggle_session_id = session_id.clone();
                move |event: &ClickEvent, window, cx| {
                    // Clicking a row puts the keyboard on it, which is what
                    // makes the arrow keys walk the tree from there.
                    window.focus(&focus_handle, cx);
                    // A double click folds or unfolds the branch this row owns,
                    // the same gesture its parent row answers to. The first
                    // click has already selected the row.
                    if event.click_count() > 1 && has_children {
                        let _ = entity.update(cx, |this, cx| {
                            this.toggle_delegated_branch(&branch_toggle_session_id, cx);
                        });
                        return;
                    }
                    let Some(session_id) = click_session.clone() else {
                        return;
                    };
                    let _ = entity.update(cx, |this, cx| {
                        this.select_session(session_id, cx);
                    });
                }
            })
            .child(
                h_flex()
                    .size_full()
                    .min_w_0()
                    .gap(px(SIDEBAR_DELEGATED_ROW_GAP))
                    .items_center()
                    .pl(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))
                    .child(guides)
                    .child(
                        div()
                            .debug_selector({
                                let selector = format!("delegated-logo-{session_id}");
                                move || selector.clone()
                            })
                            .flex_none()
                            .child(sidebar_agent_logo(
                                node.agent_id
                                    .as_ref()
                                    .map(AgentId::as_str)
                                    .unwrap_or("agent"),
                                selected,
                                cx,
                            )),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .when(selected, |this| this.font_semibold())
                                            .group_hover(&hover_group, |style| {
                                                style.text_color(cx.theme().sidebar_foreground)
                                            })
                                            .child(
                                                node.task_title
                                                    .clone()
                                                    .unwrap_or_else(|| node.title.clone()),
                                            ),
                                    )
                                    .when_some(
                                        self.render_sidebar_active_control_marks(
                                            &session_id,
                                            "delegated-session",
                                            cx,
                                        ),
                                        |this, marks| this.child(marks),
                                    ),
                            )
                            .when_some(summary, |column, summary| {
                                let color = if summary.asks_for_user {
                                    cx.theme().warning
                                } else {
                                    cx.theme().muted_foreground
                                };
                                column.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(color)
                                        .child(summary.line),
                                )
                            }),
                    )
                    .children(disclosure)
                    .when_some(status_column, |row, column| row.child(column)),
            );
        row.into_any_element()
    }

    /// The ownership tree in the order the sidebar draws it.
    ///
    /// Depth-first, children after their parent, skipping what a collapsed
    /// branch hides — the same walk the renderer performs, so "the next visible
    /// node" means the next row the reader can actually see.
    pub(in crate::app) fn delegated_visible_order(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        self.sidebar_visible_session_ids
            .iter()
            .filter(|id| seen.insert((*id).clone()))
            .cloned()
            .collect()
    }

    pub(in crate::app) fn delegated_tree_key(
        &mut self,
        session_id: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ordered = self.delegated_visible_order();
        let index = ordered.iter().position(|id| id == session_id);
        let mut target = None;
        match key {
            "left"
                if self.delegated_has_children(session_id)
                    && !self.delegated_branch_is_collapsed(session_id) =>
            {
                self.toggle_delegated_branch(session_id, cx);
            }
            "left" => {
                target = self
                    .delegated_tree
                    .get(session_id)
                    .and_then(|node| node.parent_session_ref.as_ref())
                    .map(|parent| parent.id.clone())
                    .filter(|parent| ordered.contains(parent))
            }
            "right"
                if self.delegated_has_children(session_id)
                    && self.delegated_branch_is_collapsed(session_id) =>
            {
                self.toggle_delegated_branch(session_id, cx);
            }
            "right" => {
                target = self
                    .delegated_children(session_id)
                    .into_iter()
                    .find(|node| {
                        self.delegated_child_visible_in_branch(session_id, &node.session_ref.id)
                    })
                    .map(|node| node.session_ref.id.clone())
            }
            "up" => {
                target = index
                    .and_then(|index| index.checked_sub(1))
                    .and_then(|index| ordered.get(index).cloned())
            }
            "down" => target = index.and_then(|index| ordered.get(index + 1).cloned()),
            "home" => target = ordered.first().cloned(),
            "end" => target = ordered.last().cloned(),
            "enter" | "space" => target = Some(session_id.to_string()),
            _ => {}
        }
        if let Some(target) = target.and_then(|id| VibexSessionId::parse(id).ok()) {
            let focus = self
                .delegated_row_focus
                .borrow_mut()
                .entry(target.as_str().to_string())
                .or_insert_with(|| cx.focus_handle())
                .clone();
            self.select_session(target, cx);
            window.focus(&focus, cx);
        }
    }

    /// Delegated children of one session, in creation order.
    pub(in crate::app) fn delegated_children(
        &self,
        parent_session_id: &str,
    ) -> Vec<&SessionTreeNode> {
        self.delegated_pages
            .get(&Some(parent_session_id.to_string()))
            .into_iter()
            .flat_map(|page| page.session_ids.iter())
            .filter_map(|id| self.delegated_tree.get(id))
            .collect()
    }

    /// Group ids of one project, in sidebar order.
    pub(in crate::app) fn sidebar_group_ids_for_project(&self, project_id: &str) -> Vec<String> {
        self.ui_state
            .sidebar
            .organization
            .groups_for_project(project_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// Group ids anchored to one Worktree, in sidebar order.
    pub(in crate::app) fn sidebar_group_ids_for_workspace(
        &self,
        project_id: &str,
        workspace_id: &str,
    ) -> Vec<String> {
        self.ui_state
            .sidebar
            .organization
            .groups_for_workspace(project_id, workspace_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// The selected sessions as one group, when they can form one.
    ///
    /// A group is single-Worktree, so a selection spanning Worktrees cannot
    /// become one group; the action stays disabled instead of splitting it.
    pub(in crate::app) fn sidebar_group_creation_candidates(
        &self,
    ) -> Option<(String, String, Vec<String>)> {
        let batch_rt = self.sidebar_batch_runtime_id();
        self.sidebar_group_creation_candidates_for_runtime(
            &batch_rt,
            &self.sidebar_state.selected_ids,
        )
    }

    /// The shift/ctrl selection as one group, when it can form one.
    ///
    /// The multi-select a plain click builds is the same selection the drag
    /// gesture carries, so a right click on it can offer the group directly
    /// instead of sending the user through batch mode first.
    pub(in crate::app) fn sidebar_move_group_creation_candidates(
        &mut self,
    ) -> Option<(String, String, Vec<String>)> {
        if self.sidebar_move_selected_items.is_empty() {
            return None;
        }
        self.refresh_sidebar_selection_index();
        if let Some(resolved) = self.sidebar_selection_index.group_creation.clone() {
            return resolved;
        }
        // A group holds one Worktree, so the walk runs once for the frame
        // instead of once per row that offers the item.
        let selected = self.sidebar_selection_index.selected_sessions.clone();
        let candidates = self.sidebar_group_creation_candidates_for(&selected);
        self.sidebar_selection_index.group_creation = Some(candidates.clone());
        candidates
    }

    pub(in crate::app) fn sidebar_move_group_creation_candidates_read(
        &self,
    ) -> Option<(String, String, Vec<String>)> {
        if self.sidebar_move_selected_items.is_empty() {
            return None;
        }
        if let Some(resolved) = self.sidebar_selection_index.group_creation.clone() {
            return resolved;
        }
        self.sidebar_group_creation_candidates_for(&self.sidebar_selection_index.selected_sessions)
    }

    pub(in crate::app) fn sidebar_group_creation_candidates_for(
        &self,
        selected_ids: &BTreeSet<String>,
    ) -> Option<(String, String, Vec<String>)> {
        let active_id = self.active_sidebar_runtime_id();
        self.sidebar_group_creation_candidates_for_runtime(&active_id, selected_ids)
    }

    pub(in crate::app) fn sidebar_group_creation_candidates_for_runtime(
        &self,
        runtime_id: &str,
        selected_ids: &BTreeSet<String>,
    ) -> Option<(String, String, Vec<String>)> {
        if selected_ids.is_empty() {
            return None;
        }
        let mirror_sessions;
        let sessions: &[AgentSession] = if self.sidebar_runtime_uses_focal_live(runtime_id) {
            &self.sessions
        } else {
            let mirror = self.sidebar_mirrors.get(runtime_id)?;
            mirror_sessions = mirror.to_projection_inputs().1;
            &mirror_sessions
        };
        let mut scope: Option<(String, String)> = None;
        let mut session_ids = Vec::new();
        for session in sessions {
            let session_id = session.id.as_str();
            if !selected_ids.contains(session_id) {
                continue;
            }
            let candidate = (
                session.project_id.as_str().to_string(),
                session.workspace_id.as_str().to_string(),
            );
            match scope.as_ref() {
                Some(existing) if existing != &candidate => return None,
                Some(_) => {}
                None => scope = Some(candidate),
            }
            session_ids.push(session_id.to_string());
        }
        scope.map(|(project_id, workspace_id)| (project_id, workspace_id, session_ids))
    }

    /// The groups a whole selection could join, by id and name.
    ///
    /// A group is single-Worktree, so a selection spanning Worktrees has no
    /// common destination; the submenu stays empty instead of listing groups
    /// that would silently drop rows.
    pub(in crate::app) fn sidebar_group_join_candidates_for_sessions(
        &self,
        session_ids: &[String],
    ) -> Vec<(String, String)> {
        let mut scope: Option<(String, String)> = None;
        for session_id in session_ids {
            let Some(session) = self.registered_session(session_id) else {
                return Vec::new();
            };
            let candidate = (
                session.project_id.as_str().to_string(),
                session.workspace_id.as_str().to_string(),
            );
            match scope.as_ref() {
                Some(existing) if existing != &candidate => return Vec::new(),
                Some(_) => {}
                None => scope = Some(candidate),
            }
        }
        let Some((project_id, workspace_id)) = scope else {
            return Vec::new();
        };
        self.sidebar_group_ids_for_workspace(&project_id, &workspace_id)
            .into_iter()
            .filter_map(|group_id| {
                self.ui_state
                    .sidebar
                    .organization
                    .group(&group_id)
                    .map(|group| (group_id, group.name.clone()))
            })
            .collect()
    }

    /// Whether any session of a selection already belongs to a group.
    pub(in crate::app) fn sidebar_selection_has_group_members(
        &self,
        session_ids: &[String],
    ) -> bool {
        session_ids.iter().any(|session_id| {
            self.ui_state
                .sidebar
                .organization
                .group_of_session(session_id)
                .is_some()
        })
    }

    /// Turns the current selection into a session group.
    pub(in crate::app) fn create_session_group_from_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let batch_rt = self.sidebar_batch_runtime_id();
        let Some((project_id, workspace_id, session_ids)) = self
            .sidebar_group_creation_candidates_for_runtime(
                &batch_rt,
                &self.sidebar_state.selected_ids,
            )
        else {
            return;
        };
        self.create_session_group_for_runtime(
            &batch_rt,
            &project_id,
            &workspace_id,
            &session_ids,
            window,
            cx,
        );
    }

    /// Turns the shift/ctrl selection into a session group.
    pub(in crate::app) fn create_session_group_from_move_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, workspace_id, session_ids)) =
            self.sidebar_move_group_creation_candidates()
        else {
            return;
        };
        self.create_session_group(&project_id, &workspace_id, &session_ids, window, cx);
    }

    pub(in crate::app) fn create_session_group_for_runtime(
        &mut self,
        runtime_id: &str,
        project_id: &str,
        workspace_id: &str,
        session_ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_focal_sidebar_runtime(runtime_id) {
            self.create_session_group(project_id, workspace_id, session_ids, window, cx);
            return;
        }
        let view = self.sidebar_organization_view_for_runtime(runtime_id);
        let name = view.organization.next_available_group_name(
            project_id,
            workspace_id,
            self.strings().sidebar_group_stem,
        );
        let parent_folder_id = view.organization.common_parent_folder(
            &session_ids
                .iter()
                .cloned()
                .map(SidebarOrganizationItem::Session)
                .collect::<Vec<_>>(),
        );
        let Ok((_, created_group_id)) = self.enqueue_sidebar_mutation_for_runtime_with_ids(
            runtime_id,
            vibex_core::RemoteSidebarOrganizationMutation::CreateGroup {
                name,
                project_id: project_id.to_string(),
                workspace_id: workspace_id.to_string(),
                member_session_ids: session_ids.to_vec(),
                parent_folder_id,
            },
            cx,
        ) else {
            return;
        };
        self.exit_sidebar_batch_mode();
        self.clear_sidebar_move_selection();
        self.begin_sidebar_group_rename_for_runtime(
            runtime_id.to_string(),
            created_group_id,
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn create_session_group(
        &mut self,
        project_id: &str,
        workspace_id: &str,
        session_ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .ui_state
            .sidebar
            .organization
            .next_available_group_name(project_id, workspace_id, self.strings().sidebar_group_stem);
        let group_id = RequestId::new().to_string();
        let session_workspaces = self.sidebar_session_workspaces();
        // A group built from rows the reader filed together stays where those
        // rows are. The group is a sibling of its members, so it inherits the
        // folder they all share; members filed apart keep the group at the
        // project root, which is the only place they have in common.
        let parent_folder_id = self.ui_state.sidebar.organization.common_parent_folder(
            &session_ids
                .iter()
                .cloned()
                .map(SidebarOrganizationItem::Session)
                .collect::<Vec<_>>(),
        );
        let parent_folder_id_for_remote = parent_folder_id.clone();
        if !self.ui_state.sidebar.organization.create_group(
            &group_id,
            name.clone(),
            project_id,
            workspace_id,
            session_ids,
            &session_workspaces,
            parent_folder_id,
        ) {
            return;
        }
        // Either selection may have started the group, and both stop meaning
        // anything once their sessions belong to it.
        self.sidebar_batch_mode = false;
        self.sidebar_batch_runtime_id = None;
        self.sidebar_state.clear_selection();
        self.clear_sidebar_move_selection();
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation_with_created_group(
            vibex_core::RemoteSidebarOrganizationMutation::CreateGroup {
                name,
                project_id: project_id.to_string(),
                workspace_id: workspace_id.to_string(),
                member_session_ids: session_ids.to_vec(),
                parent_folder_id: parent_folder_id_for_remote,
            },
            group_id.clone(),
            cx,
        );
        // Naming happens in place: the new group is the only row the user is
        // looking at, so the rename field is the natural next step.
        self.begin_sidebar_group_rename(group_id, window, cx);
        cx.notify();
    }

    pub(in crate::app) fn sidebar_session_projects(&self) -> BTreeMap<String, String> {
        let mut projects = self.sidebar_session_project_scopes();
        for session in &self.sessions {
            projects
                .entry(session.id.as_str().to_string())
                .or_insert_with(|| session.project_id.as_str().to_string());
        }
        for session in self.delegated_sessions.values() {
            projects
                .entry(session.id.as_str().to_string())
                .or_insert_with(|| session.project_id.as_str().to_string());
        }
        projects
    }

    pub(in crate::app) fn sidebar_session_project_scopes(&self) -> BTreeMap<String, String> {
        let mut projects = BTreeMap::new();
        let runtime_id = self.active_sidebar_runtime_id();
        if self.sessions_loaded
            && let Some(cached) = self.sidebar_store.cached_projection(&runtime_id)
        {
            for group in cached.iter() {
                let project_id = group.project.id.as_str().to_string();
                for session in &group.compact_sessions {
                    projects
                        .entry(session.id.as_str().to_string())
                        .or_insert_with(|| project_id.clone());
                }
            }
            return projects;
        }
        let (workspaces, sessions) = self.sidebar_visible_workspaces_and_sessions();
        for group in sidebar_project_projections_with_workspace_order_and_sort(
            &workspaces,
            &sessions,
            &self.workspace_contexts,
            &self.ui_state.sidebar.project_order,
            &self.sidebar_state.row_order,
            self.ui_state.sidebar.session_order_anchored_at_ms,
            &self.ui_state.sidebar.workspace_order,
            &self.sidebar_state.pinned_ids,
            self.ui_state.sidebar.session_sort,
            "",
        ) {
            let project_id = group.project.id.as_str().to_string();
            for session in group.compact_sessions {
                projects
                    .entry(session.id.as_str().to_string())
                    .or_insert_with(|| project_id.clone());
            }
        }
        projects
    }

    /// Whether two sidebar rows may be moved together.
    ///
    /// Only the project has to agree: a move is a placement inside one project,
    /// and the pinned band is an order the sidebar paints rather than a boundary
    /// a move cannot cross. Requiring the same pinned state here made a range
    /// that started on a pinned row and ended below it collapse to the row the
    /// user clicked last, so a multi-selection silently became one row — and
    /// only one session joined or left a group.
    pub(in crate::app) fn sidebar_move_selection_scope_matches(
        &self,
        project_scopes: &BTreeMap<String, SidebarRowScope>,
        left: &SidebarOrganizationItem,
        right: &SidebarOrganizationItem,
    ) -> bool {
        sidebar_items_share_move_scope(project_scopes, left, right)
    }

    pub(in crate::app) fn collect_sidebar_move_selection_items(
        &self,
        available: &[SidebarOrganizationItem],
        parent_folder_id: Option<&str>,
        kind: SidebarMoveSelectionKind,
        output: &mut Vec<SidebarOrganizationItem>,
        depth: usize,
    ) {
        if depth > 32 {
            return;
        }
        let mut children = self
            .ui_state
            .sidebar
            .organization
            .ordered_children(parent_folder_id, available);
        if kind == SidebarMoveSelectionKind::Session {
            let (pinned, unpinned): (Vec<_>, Vec<_>) = children.into_iter().partition(|item| {
                matches!(item, SidebarOrganizationItem::Session(id) if self.sidebar_state.pinned_ids.contains(id))
            });
            children = pinned.into_iter().chain(unpinned).collect();
        }
        for item in children {
            match (&item, kind) {
                (SidebarOrganizationItem::Project(_), SidebarMoveSelectionKind::Project)
                | (SidebarOrganizationItem::Session(_), SidebarMoveSelectionKind::Session) => {
                    output.push(item);
                }
                (SidebarOrganizationItem::Folder(folder_id), _)
                    if !self
                        .ui_state
                        .sidebar
                        .organization
                        .collapsed_folder_ids
                        .contains(folder_id) =>
                {
                    self.collect_sidebar_move_selection_items(
                        available,
                        Some(folder_id),
                        kind,
                        output,
                        depth + 1,
                    );
                }
                _ => {}
            }
        }
    }

    pub(in crate::app) fn sidebar_move_selection_order(
        &self,
        target: &SidebarOrganizationItem,
        groups: &[SidebarProjectProjection],
        project_scopes: &BTreeMap<String, SidebarRowScope>,
    ) -> Vec<SidebarOrganizationItem> {
        let (kind, available) = match target {
            SidebarOrganizationItem::Project(_) => {
                let mut available = self
                    .ui_state
                    .sidebar
                    .organization
                    .folders
                    .iter()
                    .filter(|(_, folder)| folder.project_id.is_none())
                    .map(|(id, _)| SidebarOrganizationItem::Folder(id.clone()))
                    .collect::<Vec<_>>();
                available.extend(groups.iter().map(|group| {
                    SidebarOrganizationItem::Project(group.project.id.as_str().to_string())
                }));
                (SidebarMoveSelectionKind::Project, available)
            }
            SidebarOrganizationItem::Session(session_id) => {
                let Some(scope) = project_scopes.get(session_id) else {
                    return vec![target.clone()];
                };
                let project_id = scope
                    .project_scope
                    .as_deref()
                    .unwrap_or(scope.project_id.as_str());
                let Some(group) = groups
                    .iter()
                    .find(|group| group.project.id.as_str() == project_id)
                else {
                    return vec![target.clone()];
                };
                let mut available = self
                    .ui_state
                    .sidebar
                    .organization
                    .folders
                    .iter()
                    .filter(|(_, folder)| folder.project_id.as_deref() == Some(project_id))
                    .map(|(id, _)| SidebarOrganizationItem::Folder(id.clone()))
                    .collect::<Vec<_>>();
                available.extend(group.compact_sessions.iter().map(|session| {
                    SidebarOrganizationItem::Session(session.id.as_str().to_string())
                }));
                (SidebarMoveSelectionKind::Session, available)
            }
            SidebarOrganizationItem::Group(group_id) => {
                let Some(project_id) = self
                    .ui_state
                    .sidebar
                    .organization
                    .group(group_id)
                    .map(|group| group.project_id.clone())
                else {
                    return vec![target.clone()];
                };
                let Some(projection) = groups
                    .iter()
                    .find(|group| group.project.id.as_str() == project_id)
                else {
                    return vec![target.clone()];
                };
                let mut available = self
                    .ui_state
                    .sidebar
                    .organization
                    .folders
                    .iter()
                    .filter(|(_, folder)| folder.project_id.as_deref() == Some(project_id.as_str()))
                    .map(|(id, _)| SidebarOrganizationItem::Folder(id.clone()))
                    .collect::<Vec<_>>();
                available.extend(projection.compact_sessions.iter().map(|session| {
                    SidebarOrganizationItem::Session(session.id.as_str().to_string())
                }));
                available.extend(
                    self.sidebar_group_ids_for_project(&project_id)
                        .into_iter()
                        .map(SidebarOrganizationItem::Group),
                );
                (SidebarMoveSelectionKind::Session, available)
            }
            SidebarOrganizationItem::Folder(_) => return Vec::new(),
        };
        let mut ordered = Vec::new();
        self.collect_sidebar_move_selection_items(&available, None, kind, &mut ordered, 0);
        if ordered.iter().any(|item| item == target) {
            ordered
        } else {
            vec![target.clone()]
        }
    }

    /// The session rows of one project, in the order the column painted them.
    ///
    /// A shift range has to span the rows that sit between its two ends *on
    /// screen*, and the placement walk above does not describe that order. A
    /// session band is painted through the reader's session order and split into
    /// a pinned and an unpinned run, a group paints its members from the group
    /// itself rather than from the band they are filed in, and a delegated child
    /// is painted under its parent with no placement of its own. A range taken
    /// from the placements therefore skipped rows the reader could see between
    /// the anchor and the clicked row, which broke the selection into holes.
    ///
    /// The renderer records every session row it draws — including the rows a
    /// long band virtualizes offscreen — in `sidebar_visible_session_ids`, in
    /// paint order. That recording is the order a range reads here. Only rows
    /// that can move with `target` survive: the recording is the whole column,
    /// and a range never spans two projects. A project row keeps the placement
    /// order, because the root column paints projects in exactly that order.
    ///
    /// A column that has not painted since it was cleared has no recording yet.
    /// The placement order answers until it does, so the first click after a
    /// switch of authority still spans a range instead of collapsing to one row.
    pub(in crate::app) fn sidebar_painted_move_order(
        &self,
        target: &SidebarOrganizationItem,
        groups: &[SidebarProjectProjection],
        project_scopes: &BTreeMap<String, SidebarRowScope>,
    ) -> Vec<SidebarOrganizationItem> {
        if !matches!(target, SidebarOrganizationItem::Session(_))
            || self.sidebar_visible_session_ids.is_empty()
        {
            return self.sidebar_move_selection_order(target, groups, project_scopes);
        }
        sidebar_painted_session_order(&self.sidebar_visible_session_ids, target, project_scopes)
    }

    /// Whether a move selection is on screen.
    ///
    /// The current session only joins a move while a selection exists: on its
    /// own it is just the session the workbench is showing, and dragging its row
    /// moves that row alone.
    pub(in crate::app) fn sidebar_move_selection_is_active(&self) -> bool {
        !self.sidebar_move_selected_items.is_empty()
    }

    /// Whether a row is part of the move the user is assembling.
    ///
    /// The current session's row carries a wash the user cannot tell apart from
    /// a move-selected row (`sidebar_selected_session_background` and
    /// `sidebar_move_selected_background` are the same accent at nearly the same
    /// strength), so it counts as selected while a selection is on screen. The
    /// rows the sidebar paints highlighted are exactly the rows a drag carries
    /// and a group drop acts on.
    pub(in crate::app) fn sidebar_row_is_move_selected(
        &self,
        item: &SidebarOrganizationItem,
    ) -> bool {
        if self.sidebar_move_selected_items.contains(item) {
            return true;
        }
        let SidebarOrganizationItem::Session(session_id) = item else {
            return false;
        };
        self.sidebar_move_selection_is_active()
            && self
                .selected_session_id
                .as_ref()
                .is_some_and(|selected| selected.as_str() == session_id)
    }

    /// The row of the session the workbench shows, when one is on screen.
    ///
    /// That row wears the selected wash while a move selection exists without
    /// being in the clicked set, so every click that extends the selection has
    /// to be able to reach it.
    pub(in crate::app) fn sidebar_current_session_item(&self) -> Option<SidebarOrganizationItem> {
        self.selected_session_id
            .as_ref()
            .map(|session_id| SidebarOrganizationItem::Session(session_id.as_str().to_string()))
    }

    /// The rows a move acts on, in a stable order.
    ///
    /// This is the shift/ctrl selection plus the current session's row while a
    /// selection is on screen — the set the sidebar shows as selected. Reading
    /// the clicked selection alone moved fewer rows than the user could see.
    pub(in crate::app) fn sidebar_move_selection_items(&self) -> Vec<SidebarOrganizationItem> {
        let mut items = self
            .sidebar_move_selected_items
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if self.sidebar_move_selection_is_active()
            && let Some(item) = self.sidebar_current_session_item()
            && !items.contains(&item)
        {
            items.push(item);
        }
        items
    }

    /// The items a drag carries: the whole selection, in sidebar order.
    ///
    /// The order comes from the placement tree, which does not list every row the
    /// sidebar paints — a group draws its members from the group, so a member
    /// whose placement sits inside a collapsed folder is on screen without being
    /// in that order. Reading the payload out of the order alone therefore
    /// dropped those rows and shrank a multi-selection to the one row the drag
    /// started on, so only one session joined or left the group. Anything the
    /// order does not know is appended instead.
    pub(in crate::app) fn sidebar_drag_items(
        &mut self,
        primary: &SidebarOrganizationItem,
    ) -> Vec<SidebarOrganizationItem> {
        if !self.sidebar_row_is_move_selected(primary) {
            return vec![primary.clone()];
        }
        self.sidebar_selection_slice(primary).items.clone()
    }

    /// Rebuilds the frame's selection index when the selection it describes
    /// changed, and resolves the parts every row reads.
    ///
    /// The index is the frame's answer to what the selection covers: the scope of
    /// every session row, the rows the sidebar paints as selected, and the group
    /// the shift/ctrl selection could become. Resolving any of them walks the
    /// session list, so they are resolved once instead of once per painted row.
    pub(in crate::app) fn refresh_sidebar_selection_index(&mut self) {
        let current_session = self
            .selected_session_id
            .as_ref()
            .map(|session_id| session_id.as_str().to_string());
        if self.sidebar_selection_index.selection != self.sidebar_move_selected_items
            || self.sidebar_selection_index.current_session != current_session
        {
            self.sidebar_selection_index = SidebarSelectionIndex {
                selection: self.sidebar_move_selected_items.clone(),
                current_session,
                ..SidebarSelectionIndex::default()
            };
        }
        if self.sidebar_selection_index.built {
            return;
        }
        // Scopes come from the unfiltered projection: a selected row that the
        // current filter hides still has to compare against the band it was
        // filed in, or extending a selection would silently drop it.
        let groups = self.sidebar_workspace_groups("");
        let scopes = self.sidebar_row_scopes(&groups);
        let selected = self.sidebar_move_selection_items();
        let members = selected.iter().cloned().collect::<BTreeSet<_>>();
        let selected_sessions = members
            .iter()
            .filter_map(|item| match item {
                SidebarOrganizationItem::Session(session_id) => Some(session_id.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let index = &mut self.sidebar_selection_index;
        index.scopes = scopes;
        index.effective = selected;
        index.effective_members = members;
        index.selected_sessions = selected_sessions;
        index.built = true;
    }

    /// The multi-selection as it applies to `primary`, resolved once per project.
    ///
    /// Every row of one project asks the same question — which selected rows a
    /// drag from here carries, and what its batch commands act on — so the answer
    /// is resolved on the first row of the project and reused by the remaining
    /// rows for the rest of the frame.
    pub(in crate::app) fn sidebar_selection_slice(
        &mut self,
        primary: &SidebarOrganizationItem,
    ) -> Rc<SidebarSelectionSlice> {
        self.refresh_sidebar_selection_index();
        // The slice is what the reader sees selected, so it is resolved against
        // the rows the column paints under the current filter.
        let groups = self.sidebar_filtered_groups();
        match primary {
            SidebarOrganizationItem::Session(session_id) => {
                let Some(scope) = self.sidebar_selection_index.scopes.get(session_id).cloned()
                else {
                    return Rc::new(self.build_sidebar_selection_slice(primary, &groups));
                };
                if let Some(slice) = self.sidebar_selection_index.slices.get(&scope).cloned() {
                    return slice;
                }
                let slice = Rc::new(self.build_sidebar_selection_slice(primary, &groups));
                self.sidebar_selection_index
                    .slices
                    .insert(scope, slice.clone());
                slice
            }
            SidebarOrganizationItem::Project(_) => {
                if let Some(slice) = self.sidebar_selection_index.project_slice.clone() {
                    return slice;
                }
                let slice = Rc::new(self.build_sidebar_selection_slice(primary, &groups));
                self.sidebar_selection_index.project_slice = Some(slice.clone());
                slice
            }
            _ => Rc::new(self.build_sidebar_selection_slice(primary, &groups)),
        }
    }

    /// Resolves one project's slice of the multi-selection.
    ///
    /// The slice is the effective selection, in sidebar order, restricted to the
    /// rows that can move with `primary`; the batch commands read the same set, so
    /// the menu and the drag gesture never disagree about what is selected.
    pub(in crate::app) fn build_sidebar_selection_slice(
        &self,
        primary: &SidebarOrganizationItem,
        groups: &[SidebarProjectProjection],
    ) -> SidebarSelectionSlice {
        let project_scopes = &self.sidebar_selection_index.scopes;
        let mut items = self
            .sidebar_move_selection_order(primary, groups, project_scopes)
            .into_iter()
            .filter(|item| {
                self.sidebar_selection_index
                    .effective_members
                    .contains(item)
                    && sidebar_items_share_move_scope(project_scopes, primary, item)
            })
            .collect::<Vec<_>>();
        for item in &self.sidebar_selection_index.effective {
            if !items.contains(item)
                && sidebar_items_share_move_scope(project_scopes, primary, item)
            {
                items.push(item.clone());
            }
        }
        if !items.iter().any(|item| item == primary) {
            items.insert(0, primary.clone());
        }
        let session_ids = Rc::new(
            items
                .iter()
                .filter_map(|item| match item {
                    SidebarOrganizationItem::Session(session_id) => Some(session_id.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        );
        SidebarSelectionSlice {
            group_candidates: self.sidebar_group_join_candidates_for_sessions(&session_ids),
            has_group_members: self.sidebar_selection_has_group_members(&session_ids),
            deletion_pending: !session_ids.is_empty()
                && session_ids
                    .iter()
                    .all(|session_id| self.pending_session_deletion_ids.contains(session_id)),
            archive_pending: !session_ids.is_empty()
                && session_ids
                    .iter()
                    .all(|session_id| self.pending_session_archive_ids.contains(session_id)),
            auto_continue_enabled: session_ids
                .iter()
                .all(|session_id| self.auto_continue_enabled_for(session_id)),
            auto_continue_paused: session_ids
                .iter()
                .any(|session_id| self.auto_continue_paused_session_ids.contains(session_id)),
            pinned: session_ids
                .iter()
                .all(|session_id| self.sidebar_state.pinned_ids.contains(session_id)),
            items,
            session_ids,
        }
    }

    /// The batch commands a row's menu offers while it is part of a selection.
    ///
    /// A right click inside a shift/ctrl selection makes the whole selection the
    /// target of every command the menu offers. `None` keeps the per-session menu
    /// for a right click on a row outside it, so a batch command never appears
    /// for a selection the user cannot see.
    ///
    /// The test reads the whole painted selection rather than the clicked set:
    /// the current session's row joins it while a selection is on screen, and
    /// counting the clicked set alone left a selection of two rows without the
    /// batch commands the drag badge says it carries.
    pub(in crate::app) fn sidebar_batch_selection(
        &mut self,
        primary: &SidebarOrganizationItem,
    ) -> Option<Rc<SidebarSelectionSlice>> {
        if !self.sidebar_row_is_move_selected(primary) {
            return None;
        }
        self.refresh_sidebar_selection_index();
        if self.sidebar_selection_index.effective_members.len() < 2 {
            return None;
        }
        let slice = self.sidebar_selection_slice(primary);
        (slice.session_ids.len() > 1).then_some(slice)
    }

    pub(in crate::app) fn sidebar_selection_slice_read(
        &self,
        primary: &SidebarOrganizationItem,
        groups: &[SidebarProjectProjection],
    ) -> Rc<SidebarSelectionSlice> {
        match primary {
            SidebarOrganizationItem::Session(session_id) => {
                if let Some(scope) = self.sidebar_selection_index.scopes.get(session_id)
                    && let Some(slice) = self.sidebar_selection_index.slices.get(scope)
                {
                    return slice.clone();
                }
                Rc::new(self.build_sidebar_selection_slice(primary, groups))
            }
            SidebarOrganizationItem::Project(_) => self
                .sidebar_selection_index
                .project_slice
                .clone()
                .unwrap_or_else(|| Rc::new(self.build_sidebar_selection_slice(primary, groups))),
            _ => Rc::new(self.build_sidebar_selection_slice(primary, groups)),
        }
    }

    pub(in crate::app) fn sidebar_drag_items_read(
        &self,
        primary: &SidebarOrganizationItem,
        groups: &[SidebarProjectProjection],
    ) -> Vec<SidebarOrganizationItem> {
        if !self.sidebar_row_is_move_selected(primary) {
            return vec![primary.clone()];
        }
        self.sidebar_selection_slice_read(primary, groups)
            .items
            .clone()
    }

    pub(in crate::app) fn sidebar_batch_selection_read(
        &self,
        primary: &SidebarOrganizationItem,
        groups: &[SidebarProjectProjection],
    ) -> Option<Rc<SidebarSelectionSlice>> {
        if !self.sidebar_row_is_move_selected(primary) {
            return None;
        }
        if self.sidebar_selection_index.effective_members.len() < 2 {
            return None;
        }
        let slice = self.sidebar_selection_slice_read(primary, groups);
        (slice.session_ids.len() > 1).then_some(slice)
    }

    /// Every session row's move scope, resolved from one sidebar projection.
    ///
    /// The map is what makes the scope test cheap: without it the projection was
    /// rebuilt for every candidate row of every selected row. A session the
    /// projection does not list keeps no scope of its own and only matches a row
    /// of the same project.
    pub(in crate::app) fn sidebar_row_scopes(
        &self,
        groups: &[SidebarProjectProjection],
    ) -> BTreeMap<String, SidebarRowScope> {
        let mut project_scopes = BTreeMap::new();
        for group in groups {
            let project_id = group.project.id.as_str();
            for session in &group.compact_sessions {
                project_scopes
                    .entry(session.id.as_str())
                    .or_insert(project_id);
            }
        }
        self.sessions
            .iter()
            .map(|session| {
                let session_id = session.id.as_str();
                (
                    session_id.to_string(),
                    SidebarRowScope {
                        project_scope: project_scopes
                            .get(session_id)
                            .map(|scope| (*scope).to_string()),
                        project_id: session.project_id.clone(),
                    },
                )
            })
            .collect()
    }

    pub(in crate::app) fn update_sidebar_move_selection(
        &mut self,
        item: SidebarOrganizationItem,
        shift: bool,
        toggle: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let selection_only = shift || toggle;
        // A click that does not extend the selection replaces it outright, so
        // only an extending click pays for the scope maps the range needs.
        let (groups, project_scopes) = if selection_only {
            let groups = self.sidebar_filtered_groups();
            let project_scopes = self.sidebar_row_scopes(&groups);
            (groups, project_scopes)
        } else {
            (Rc::new(Vec::new()), BTreeMap::new())
        };
        // The rows the sidebar paints are the rows a click extends, so the
        // current session's row joins the clicked set: it wears the same wash
        // while a selection is on screen, and a click that read the set alone
        // left it out of the range and out of the row menus' count.
        let mut selected = self.sidebar_move_selected_items.clone();
        if selection_only && let Some(current) = self.sidebar_current_session_item() {
            selected.insert(current);
        }
        // A ctrl click that reaches outside the scope the selection shares starts
        // a new one rather than holding rows a batch cannot cover.
        if toggle
            && !shift
            && selected.iter().any(|candidate| {
                !self.sidebar_move_selection_scope_matches(&project_scopes, candidate, &item)
            })
        {
            selected.clear();
        }
        // A shift range starts where the last click left the anchor, and at the
        // row the sidebar shows as selected while no click has set one: a plain
        // click selects its row and then navigates to it, and the navigation
        // drops the anchor the click had just written.
        let anchor = self
            .sidebar_move_selection_anchor
            .clone()
            .or_else(|| self.sidebar_current_session_item());
        let compatible = anchor.as_ref().is_some_and(|anchor| {
            self.sidebar_move_selection_scope_matches(&project_scopes, anchor, &item)
        });
        // Only a range that can span its anchor needs the painted order. It is
        // read from the rows the column drew, not from a placement walk: a
        // session band is sorted by the reader's session order and split into a
        // pinned and an unpinned run, and a group paints members the placement
        // tree does not order. A range taken from the placements therefore
        // skipped rows that sat between its two ends on screen, which broke the
        // selection into visible holes.
        let order = if shift && compatible {
            self.sidebar_painted_move_order(&item, &groups, &project_scopes)
        } else {
            Vec::new()
        };
        let update = sidebar_move_selection_after_click(
            selected,
            &item,
            anchor.as_ref(),
            &order,
            shift,
            toggle,
            compatible,
        );
        self.sidebar_move_selected_items = update.items;
        self.sidebar_move_selection_anchor = update.anchor;
        cx.notify();
        selection_only
    }

    pub(in crate::app) fn clear_sidebar_move_selection(&mut self) {
        self.sidebar_move_selected_items.clear();
        self.sidebar_move_selection_anchor = None;
    }

    pub(in crate::app) fn toggle_sidebar_batch_mode(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_batch_mode {
            self.exit_sidebar_batch_mode();
            self.clear_sidebar_move_selection();
            cx.notify();
            return;
        }
        let target_rt = self
            .sidebar_toolbar_target_runtime_id()
            .unwrap_or_else(|| self.active_sidebar_runtime_id());
        self.toggle_sidebar_batch_mode_for_runtime(&target_rt, cx);
    }

    pub(in crate::app) fn toggle_sidebar_batch_mode_for_runtime(
        &mut self,
        runtime_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_batch_mode && self.sidebar_batch_runtime_id.as_deref() == Some(runtime_id) {
            self.sidebar_batch_mode = false;
            self.sidebar_batch_runtime_id = None;
            self.sidebar_state.clear_selection();
            self.clear_sidebar_move_selection();
            cx.notify();
            return;
        }
        if !self.sidebar_runtime_is_editable(runtime_id) {
            return;
        }
        self.sidebar_batch_mode = true;
        self.sidebar_batch_runtime_id = Some(runtime_id.to_string());
        self.sidebar_state.clear_selection();
        if self.is_focal_sidebar_runtime(runtime_id) {
            // A shift/ctrl selection is the same set of rows the user already
            // picked, so entering batch mode checks every one of them instead of
            // starting from an empty list.
            let carried = self
                .sidebar_move_selection_items()
                .into_iter()
                .filter_map(|item| match item {
                    SidebarOrganizationItem::Session(session_id) => Some(session_id),
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            if !carried.is_empty() {
                self.sidebar_state.selected_ids = carried;
            }
        }
        self.clear_sidebar_move_selection();
        cx.notify();
    }

    /// Replaces the postures the column keeps visible.
    ///
    /// A filter that hides the open session is still allowed: the reader is
    /// looking at the timeline, not the column, and the row comes back the
    /// moment the filter does. What a filter must not do is leave a batch
    /// selection behind that the reader can no longer see, so the selection is
    /// pruned to the rows that stay visible, the same rule a moved session
    /// already follows.
    pub(in crate::app) fn set_sidebar_session_filter(
        &mut self,
        filters: SidebarSessionFilters,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_session_filter == filters {
            return;
        }
        self.sidebar_session_filter = filters;
        // A batch action on hidden rows is the one state the column cannot
        // explain, so a narrowing filter drops the rows it hides from the
        // selection instead of quietly keeping them.
        if filters.narrowed() {
            let focal_visible = self
                .sidebar_filtered_groups()
                .iter()
                .flat_map(|group| &group.compact_sessions)
                .map(|session| session.id.as_str().to_string())
                .collect::<BTreeSet<_>>();
            let batch_rt = self.sidebar_batch_runtime_id();
            let batch_visible = if self.is_focal_sidebar_runtime(&batch_rt) {
                None
            } else {
                Some(
                    self.sidebar_filtered_groups_for_runtime(&batch_rt)
                        .iter()
                        .flat_map(|group| &group.compact_sessions)
                        .map(|session| session.id.as_str().to_string())
                        .collect::<BTreeSet<_>>(),
                )
            };
            let active_batch_visible = batch_visible.as_ref().unwrap_or(&focal_visible);
            self.sidebar_state
                .selected_ids
                .retain(|session_id| active_batch_visible.contains(session_id));
            self.sidebar_move_selected_items.retain(|item| match item {
                SidebarOrganizationItem::Session(session_id) => focal_visible.contains(session_id),
                _ => true,
            });
            if self
                .sidebar_move_selection_anchor
                .as_ref()
                .is_some_and(|anchor| !self.sidebar_move_selected_items.contains(anchor))
            {
                self.sidebar_move_selection_anchor = None;
            }
        }
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    /// Checks or unchecks one posture without closing the filter surface.
    ///
    /// Checking a posture moves the column off "All sessions", which is only
    /// the empty set. Unchecking the last checked posture returns it there
    /// instead of leaving a filter that matches nothing.
    pub(in crate::app) fn toggle_sidebar_session_filter(
        &mut self,
        filter: SidebarSessionFilter,
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        let mut filters = self.sidebar_session_filter;
        filters.toggle(filter, checked);
        self.set_sidebar_session_filter(filters, cx);
    }

    /// Checks "All sessions" and unchecks every posture under it.
    pub(in crate::app) fn clear_sidebar_session_filters(&mut self, cx: &mut Context<Self>) {
        self.set_sidebar_session_filter(SidebarSessionFilters::default(), cx);
    }

    /// Switches the order of the session rows inside every project band.
    ///
    /// Project and worktree order are independent of this choice. The sort is
    /// a persisted view preference, so it queues the UI state and tells remote
    /// clients that the projection changed.
    pub(in crate::app) fn set_sidebar_session_sort(
        &mut self,
        sort: SidebarSessionSort,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.sidebar.session_sort == sort {
            return;
        }
        self.ui_state.sidebar.session_sort = sort;
        self.queue_ui_state();
        self.invalidate_sidebar_projection_cache();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn toggle_all_batch_sessions(&mut self, cx: &mut Context<Self>) {
        // Selecting everything selects everything on screen, not everything the
        // runtime holds: a narrowed column must not quietly check rows the
        // reader cannot see, or the next batch action would act on sessions the
        // current filter is hiding. Group members travel in `compact_sessions`
        // too, so the visible projection is the complete set of painted rows.
        let batch_rt = self.sidebar_batch_runtime_id();
        if !self.sidebar_runtime_is_editable(&batch_rt) {
            return;
        }
        self.sidebar_batch_runtime_id = Some(batch_rt.clone());
        let all_ids = self
            .sidebar_filtered_groups_for_runtime(&batch_rt)
            .iter()
            .flat_map(|group| &group.compact_sessions)
            .map(|session| session.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        if !all_ids.is_empty() && self.sidebar_state.selected_ids == all_ids {
            self.sidebar_state.clear_selection();
        } else {
            self.sidebar_state.selected_ids = all_ids;
        }
        cx.notify();
    }

    /// Checks or unchecks one container's checkbox — a project row's or a
    /// folder row's — over every session that container governs.
    ///
    /// One click is all-or-nothing: a partial selection counts as unchecked, so
    /// the first click completes it and the second clears it. Anything already
    /// selected outside the container is left alone, which is what lets a
    /// reader build a selection out of several folders.
    pub(in crate::app) fn toggle_batch_sessions(
        &mut self,
        session_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let all_selected = !session_ids.is_empty()
            && session_ids
                .iter()
                .all(|id| self.sidebar_state.selected_ids.contains(id));
        for session_id in session_ids {
            if all_selected {
                self.sidebar_state.selected_ids.remove(&session_id);
            } else {
                self.sidebar_state.selected_ids.insert(session_id);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_batch_sessions_for_runtime(
        &mut self,
        runtime_id: &str,
        session_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar_runtime_is_editable(runtime_id) {
            return;
        }
        if self.sidebar_batch_runtime_id.as_deref() != Some(runtime_id) {
            self.sidebar_state.clear_selection();
            self.sidebar_batch_runtime_id = Some(runtime_id.to_string());
        }
        self.toggle_batch_sessions(session_ids, cx);
    }

    pub(in crate::app) fn toggle_single_batch_session_for_runtime(
        &mut self,
        runtime_id: &str,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar_runtime_is_editable(runtime_id) {
            return;
        }
        if self.sidebar_batch_runtime_id.as_deref() != Some(runtime_id) {
            self.sidebar_state.clear_selection();
            self.sidebar_batch_runtime_id = Some(runtime_id.to_string());
        }
        self.sidebar_state.toggle_selected(session_id);
        cx.notify();
    }

    pub(in crate::app) fn activate_workspace(
        &mut self,
        workspace: WorkspaceRecord,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.workbench.selected_workspace_id = Some(workspace.id.as_str().to_string());
        let state_owner = self.workspace_state_owner_for_workspace(&workspace.id);
        self.switch_workspace_layout_owner(state_owner.clone(), cx);
        if let Some(backend) = self.backend.clone() {
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_workspace(
                    backend,
                    workspace.id,
                    std::path::PathBuf::from(workspace.root_path),
                    state_owner,
                    cx,
                )
            });
        }
        self.queue_ui_state();
    }

    pub(crate) fn focus_worktree_operation_target(
        &mut self,
        workspace_id: vibex_core::WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self
            .workspaces
            .iter()
            .find(|(_, workspace)| workspace.id == workspace_id)
            .map(|(_, workspace)| workspace.clone())
        else {
            self.runtime_note_error = Some("worktree_target_workspace_not_found".to_string());
            cx.notify();
            return;
        };
        self.activate_workspace(workspace, cx);
        self.open_right_rail_mode(RightRailMode::Git, cx);
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_git_mode(vibex_desktop_model::GitWorkbenchMode::Changes, cx)
        });
    }

    pub(crate) fn assist_worktree_merge(
        &mut self,
        operation: GitWorktreeOperationRecord,
        cx: &mut Context<Self>,
    ) {
        if !matches!(
            operation.status,
            GitWorktreeOperationStatus::NeedsResolution
                | GitWorktreeOperationStatus::NeedsAttention
        ) {
            self.agent_error = Some("worktree_assistance_operation_inactive".to_string());
            cx.notify();
            return;
        }
        if self.worktree_assistance_task.is_some() {
            if self.worktree_assistance_operation_id.as_ref() != Some(&operation.operation_id) {
                self.runtime_note = Some("Another Worktree assistance action is starting".into());
            }
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.agent_error = Some("backend_unavailable".to_string());
            cx.notify();
            return;
        };
        if !backend
            .capabilities()
            .agent
            .supports(BackendOperation::AgentCreateSession)
            || !backend
                .capabilities()
                .git
                .supports(BackendOperation::GitWorktreeLifecycleMutate)
        {
            self.agent_error = Some("worktree_assistance_unsupported".to_string());
            cx.notify();
            return;
        }
        let Some(target_workspace_id) = operation.target_workspace_id.clone() else {
            self.agent_error = Some("worktree_target_workspace_missing".to_string());
            cx.notify();
            return;
        };
        let Some(target_workspace) = self
            .workspaces
            .iter()
            .find(|(_, workspace)| workspace.id == target_workspace_id)
            .map(|(_, workspace)| workspace.clone())
        else {
            self.agent_error = Some("worktree_target_workspace_not_found".to_string());
            cx.notify();
            return;
        };
        let runtime_selection = self
            .selected_runtime_selection()
            .or_else(|| self.new_session_runtime_selection.clone())
            .or_else(|| {
                self.runtime_catalog.as_ref().and_then(|catalog| {
                    catalog
                        .options
                        .iter()
                        .find(|option| {
                            option.availability == vibex_core::RuntimeOptionAvailability::Available
                        })
                        .map(|option| option.selection.clone())
                })
            });
        if operation.detail.assistance_session_id.is_none() && runtime_selection.is_none() {
            self.agent_error = Some("worktree_assistance_runtime_unavailable".to_string());
            cx.notify();
            return;
        }

        let operation_id = operation.operation_id.clone();
        let prompt = worktree_assistance_prompt(&operation);
        let source_branch = operation.branch.as_deref().unwrap_or("source").to_string();
        let target_branch = operation
            .detail
            .target_branch
            .as_deref()
            .unwrap_or("target")
            .to_string();
        let title = format!("Resolve merge: {source_branch} -> {target_branch}");
        let bound_session_id = operation.detail.assistance_session_id.clone();
        let target_root = target_workspace.root_path.clone();
        let target_mode = target_workspace.mode;
        let target_id = target_workspace.id.clone();
        let (session_tx, mut session_rx) = mpsc::unbounded_channel();
        self.worktree_assistance_operation_id = Some(operation_id.clone());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let session = if let Some(session_id) = bound_session_id {
                match backend.agent().open_session(session_id).await {
                    Ok(session)
                        if session.workspace_id == target_id
                            && session.archived_at_ms.is_none()
                            && session.deleted_at_ms.is_none() =>
                    {
                        session
                    }
                    Ok(_) => {
                        return Err(BackendError::conflict(
                            "worktree_assistance_session_workspace_mismatch",
                            "bound assistance Session is not active in the target Workspace",
                        ));
                    }
                    Err(_) => {
                        let selection = runtime_selection.clone().ok_or_else(|| {
                            BackendError::unsupported(
                                "worktree_assistance_runtime_unavailable",
                                "no Agent runtime is available for a replacement Session",
                            )
                        })?;
                        backend
                            .agent()
                            .create_session(
                                MutationRequest::new(CreateAgentSessionRequest {
                                    session_id: None,
                                    defer_runtime_materialization: false,
                                    runtime: selection,
                                    workspace_root: target_root.clone(),
                                    workspace_mode: target_mode,
                                    title: Some(title.clone()),
                                    safety: None,
                                    tools: Default::default(),
                                    side_chat_parent_session_id: None,
                                })
                                .with_idempotency_key(format!(
                                    "worktree-assistance-session:{}",
                                    operation_id.as_str()
                                )),
                            )
                            .await?
                    }
                }
            } else {
                let selection = runtime_selection.clone().ok_or_else(|| {
                    BackendError::unsupported(
                        "worktree_assistance_runtime_unavailable",
                        "no Agent runtime is available for an assistance Session",
                    )
                })?;
                backend
                    .agent()
                    .create_session(
                        MutationRequest::new(CreateAgentSessionRequest {
                            session_id: None,
                            defer_runtime_materialization: false,
                            runtime: selection,
                            workspace_root: target_root,
                            workspace_mode: target_mode,
                            title: Some(title),
                            safety: None,
                            tools: Default::default(),
                            side_chat_parent_session_id: None,
                        })
                        .with_idempotency_key(format!(
                            "worktree-assistance-session:{}",
                            operation_id.as_str()
                        )),
                    )
                    .await?
            };
            backend
                .git()
                .git_worktree_bind_assistance_session(
                    MutationRequest::new(GitWorktreeAssistanceSessionRequest {
                        operation_id: operation_id.clone(),
                        workspace_id: target_id,
                        session_id: session.id.clone(),
                    })
                    .with_idempotency_key(format!(
                        "worktree-assistance-bind:{}",
                        operation_id.as_str()
                    )),
                )
                .await?;
            let _ = session_tx.send(session.clone());
            let selection = backend
                .agent()
                .runtime_selection(session.id.clone())
                .await?
                .effective;
            let assistance_idempotency_key =
                format!("worktree-assistance-context:{}", operation_id.as_str());
            let send_outcome = backend
                .agent()
                .send_message(
                    MutationRequest::new(SendAgentMessageRequest {
                        session_id: session.id.clone(),
                        message_idempotency_key: assistance_idempotency_key.clone(),
                        reasoning_effort: selection.reasoning_effort.clone(),
                        desired_runtime: selection,
                        text: prompt,
                        attachments: Vec::new(),
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: vibex_core::MessageProvenance::HumanInput,
                        mentions: Vec::new(),
                    })
                    .with_idempotency_key(assistance_idempotency_key.clone()),
                )
                .await;
            if let Err(error) = send_outcome {
                if is_remote_rpc_timeout_code(&error.code) {
                    let submission = backend
                        .agent()
                        .agent_message_submission(GetMessageSubmissionRequest {
                            session_id: session.id.clone(),
                            message_idempotency_key: assistance_idempotency_key,
                        })
                        .await
                        .ok();
                    let refreshed = backend.agent().open_session(session.id.clone()).await.ok();
                    if remote_turn_timeout_is_harmless(
                        &error.code,
                        refreshed.as_ref(),
                        submission.as_ref(),
                    ) {
                        return refreshed.ok_or(error);
                    }
                }
                return Err(error);
            }
            backend.agent().open_session(session.id).await
        });
        self.agent_error = None;
        self.worktree_assistance_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let announced = session_rx.recv().await;
                if let Some(session) = announced.as_ref() {
                    let _ = entity.update(cx, |this, cx| {
                        // The creation's announcement may have arrived first and
                        // registered this session among the delegated rows it
                        // cannot place. This reply is the answer to a creation
                        // this client asked for, so the row is a navigation root
                        // here whatever the announcement decided first.
                        this.delegated_sessions.remove(session.id.as_str());
                        this.upsert_session_snapshot(session.clone());
                        this.set_session_turn_pending(&session.id, true);
                        this.reconcile_sidebar_state();
                        this.publish_sidebar_invalidation();
                        this.select_session_with_history(session.id.clone(), false, cx);
                        this.refresh_workspace_contexts(cx);
                        cx.notify();
                    });
                }
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if let Some(session) = announced.as_ref() {
                        this.set_session_turn_pending(&session.id, false);
                    }
                    this.worktree_assistance_task = None;
                    this.worktree_assistance_operation_id = None;
                    match outcome {
                        Ok(Ok(session)) => {
                            let session_id = session.id.clone();
                            this.upsert_session_snapshot(session);
                            this.reconcile_sidebar_state();
                            this.publish_sidebar_invalidation();
                            if this.selected_session_id.as_ref() == Some(&session_id) {
                                this.refresh_selected_agent_timeline(cx);
                            }
                            this.code_workbench
                                .update(cx, |workbench, cx| workbench.refresh_git(cx));
                            this.refresh_workspace_contexts(cx);
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error =
                                Some(format!("Worktree assistance task failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    /// Collapses or expands a sidebar project row.
    ///
    /// The row is a disclosure control, not a navigation target. The center
    /// timeline, the right rail, and the file/git panels all follow the selected
    /// Session, so only clicking a Session row may move that focus; activating
    /// the project's Workspace here left the rail pointing at a project the
    /// on-screen Session does not belong to.
    pub(in crate::app) fn activate_and_toggle_project(
        &mut self,
        project_id: ProjectId,
        cx: &mut Context<Self>,
    ) {
        let project_id = project_id.as_str().to_string();
        if !self.sidebar_state.collapsed_ids.remove(&project_id) {
            self.sidebar_state.collapsed_ids.insert(project_id);
        }
        self.collapsed_project_restore = None;
        self.queue_agent_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn toggle_sidebar_project(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let collapsed = if self.sidebar_state.collapsed_ids.remove(project_id) {
            false
        } else {
            self.sidebar_state
                .collapsed_ids
                .insert(project_id.to_string());
            true
        };
        self.collapsed_project_restore = None;
        self.queue_agent_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed {
                project_id: project_id.to_string(),
                collapsed,
            },
            cx,
        );
        cx.notify();
    }

    /// Collapses or expands a sidebar workspace row.
    ///
    /// Like the project row, this is a disclosure control: it never selects a
    /// Session and never moves the Workspace focus, so the right rail keeps
    /// following the Session on screen.
    pub(in crate::app) fn activate_and_toggle_sidebar_workspace(
        &mut self,
        workspace: WorkspaceRecord,
        cx: &mut Context<Self>,
    ) {
        let workspace_id = workspace.id.as_str().to_string();
        let project_id = workspace.project_id.clone();
        let previous = self.ui_state.sidebar.collapsed_workspace_ids.clone();
        let was_collapsed = previous.contains(&workspace_id);
        if was_collapsed {
            for (_, candidate) in &self.workspaces {
                if candidate.project_id == project_id {
                    self.ui_state
                        .sidebar
                        .collapsed_workspace_ids
                        .insert(candidate.id.as_str().to_string());
                }
            }
            self.ui_state
                .sidebar
                .collapsed_workspace_ids
                .remove(&workspace_id);
        } else {
            self.ui_state
                .sidebar
                .collapsed_workspace_ids
                .insert(workspace_id);
        }
        let next = self.ui_state.sidebar.collapsed_workspace_ids.clone();
        let changed = previous
            .symmetric_difference(&next)
            .cloned()
            .collect::<Vec<_>>();
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        for changed_workspace_id in changed {
            let collapsed = next.contains(&changed_workspace_id);
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed {
                    workspace_id: changed_workspace_id,
                    collapsed,
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn set_sidebar_organization_drop_target_for_runtime(
        &mut self,
        runtime_id: String,
        moving: Vec<SidebarOrganizationItem>,
        target: SidebarOrganizationItem,
        position: SidebarOrganizationDropPosition,
        cx: &mut Context<Self>,
    ) {
        let project_reorder = moving
            .iter()
            .all(|item| matches!(item, SidebarOrganizationItem::Project(_)))
            && matches!(&target, SidebarOrganizationItem::Project(_));
        let session_reorder = moving
            .iter()
            .all(|item| matches!(item, SidebarOrganizationItem::Session(_)))
            && matches!(&target, SidebarOrganizationItem::Session(_));
        if self
            .sidebar_organization_drop_target
            .as_ref()
            .is_some_and(|current| {
                current.runtime_id == runtime_id
                    && current.moving == moving
                    && current.target == target
                    && current.position == position
            })
            && self.sidebar_organization_root_drop_target.is_none()
            && (project_reorder || self.sidebar_project_drop_target.is_none())
            && (session_reorder || self.sidebar_session_drop_target.is_none())
        {
            return;
        }
        let needs_session_projects = matches!(&target, SidebarOrganizationItem::Session(_))
            || moving
                .iter()
                .any(|item| matches!(item, SidebarOrganizationItem::Session(_)));
        let session_projects = if needs_session_projects {
            self.sidebar_session_projects_for_runtime(&runtime_id)
        } else {
            BTreeMap::new()
        };
        let organization = self.sidebar_organization_state_for_runtime(&runtime_id);
        let valid = match position {
            SidebarOrganizationDropPosition::Before | SidebarOrganizationDropPosition::After => {
                organization.can_move_many_relative(&moving, &target, &session_projects)
            }
            SidebarOrganizationDropPosition::Into => match &target {
                SidebarOrganizationItem::Folder(folder_id) => {
                    organization.can_move_many_into(&moving, folder_id, &session_projects)
                }
                SidebarOrganizationItem::Project(_)
                | SidebarOrganizationItem::Session(_)
                | SidebarOrganizationItem::Group(_) => false,
            },
        };
        drop(organization);
        if !valid {
            // Keep the last valid target while the pointer crosses a gap or an
            // animated row. GPUI dispatches typed drag-move listeners beyond
            // the row that currently contains the pointer.
            return;
        }
        self.sidebar_organization_root_drop_target = None;
        if !project_reorder {
            self.sidebar_project_drop_target = None;
        }
        if !session_reorder {
            self.sidebar_session_drop_target = None;
        }
        let next = valid.then_some(SidebarOrganizationDropTarget {
            runtime_id,
            moving,
            target,
            position,
        });
        if self.sidebar_organization_drop_target != next {
            self.sidebar_organization_drop_target = next;
            cx.notify();
        }
    }

    pub(in crate::app) fn set_sidebar_organization_root_drop_target_for_runtime(
        &mut self,
        runtime_id: String,
        moving: Vec<SidebarOrganizationItem>,
        scope: SidebarOrganizationScope,
        cx: &mut Context<Self>,
    ) {
        if self
            .sidebar_organization_root_drop_target
            .as_ref()
            .is_some_and(|(current_rt, current_moving, current_scope)| {
                current_rt == &runtime_id && current_moving == &moving && current_scope == &scope
            })
            && self.sidebar_organization_drop_target.is_none()
            && self.sidebar_project_drop_target.is_none()
            && self.sidebar_session_drop_target.is_none()
        {
            return;
        }
        let needs_session_projects = moving
            .iter()
            .any(|item| matches!(item, SidebarOrganizationItem::Session(_)));
        let session_projects = if needs_session_projects {
            self.sidebar_session_projects_for_runtime(&runtime_id)
        } else {
            BTreeMap::new()
        };
        let organization = self.sidebar_organization_state_for_runtime(&runtime_id);
        let next = organization
            .can_move_many_to_scope_root(&moving, &scope, &session_projects)
            .then_some((runtime_id, moving, scope));
        drop(organization);
        if next.is_none() {
            return;
        }
        let changed = self.sidebar_organization_root_drop_target != next
            || self.sidebar_organization_drop_target.is_some()
            || self.sidebar_project_drop_target.is_some()
            || self.sidebar_session_drop_target.is_some();
        self.sidebar_organization_drop_target = None;
        self.sidebar_project_drop_target = None;
        self.sidebar_session_drop_target = None;
        self.sidebar_organization_root_drop_target = next;
        if changed {
            cx.notify();
        }
    }

    pub(in crate::app) fn apply_sidebar_organization_drop_for_runtime(
        &mut self,
        runtime_id: &str,
        moving: &[SidebarOrganizationItem],
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_focal_sidebar_runtime(runtime_id) {
            let target = self
                .sidebar_organization_drop_target
                .take()
                .filter(|target| {
                    target.runtime_id == runtime_id && target.moving.as_slice() == moving
                });
            if let Some(target) = target {
                self.sidebar_organization_root_drop_target = None;
                let _ = self.enqueue_sidebar_mutation_for_runtime(
                    runtime_id,
                    vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                        items: moving.iter().map(remote_sidebar_item_ref).collect(),
                        anchor: Some(remote_sidebar_item_ref(&target.target)),
                        position: remote_sidebar_drop_position(target.position),
                        project_id: None,
                    },
                    cx,
                );
                cx.notify();
                return true;
            }
            let Some((_, _, scope)) = self.sidebar_organization_root_drop_target.take().filter(
                |(target_rt, target_moving, _)| {
                    target_rt == runtime_id && target_moving.as_slice() == moving
                },
            ) else {
                return false;
            };
            let project_id = match &scope {
                SidebarOrganizationScope::Root => None,
                SidebarOrganizationScope::Project(project_id) => Some(project_id.clone()),
            };
            let _ = self.enqueue_sidebar_mutation_for_runtime(
                runtime_id,
                vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                    items: moving.iter().map(remote_sidebar_item_ref).collect(),
                    anchor: None,
                    position: vibex_core::RemoteSidebarDropPosition::After,
                    project_id,
                },
                cx,
            );
            cx.notify();
            return true;
        }
        let target = self
            .sidebar_organization_drop_target
            .take()
            .filter(|target| target.runtime_id == runtime_id && target.moving.as_slice() == moving);
        let session_projects = self.sidebar_session_projects();
        if target.is_none() {
            let Some((_, _, scope)) = self.sidebar_organization_root_drop_target.take().filter(
                |(target_rt, target_moving, _)| {
                    target_rt == runtime_id && target_moving.as_slice() == moving
                },
            ) else {
                return false;
            };
            let changed = self
                .ui_state
                .sidebar
                .organization
                .move_many_to_scope_root_end(moving, &scope, &session_projects);
            if changed {
                let project_id = match &scope {
                    SidebarOrganizationScope::Root => None,
                    SidebarOrganizationScope::Project(project_id) => Some(project_id.clone()),
                };
                self.queue_ui_state();
                self.invalidate_sidebar_projection_cache();
                self.publish_sidebar_invalidation();
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                        items: moving.iter().map(remote_sidebar_item_ref).collect(),
                        anchor: None,
                        position: vibex_core::RemoteSidebarDropPosition::After,
                        project_id,
                    },
                    cx,
                );
            }
            cx.notify();
            return true;
        }
        self.sidebar_organization_root_drop_target = None;
        let target = target.expect("sidebar organization target checked above");
        let organization_changed = match target.position {
            SidebarOrganizationDropPosition::Before | SidebarOrganizationDropPosition::After => {
                self.ui_state.sidebar.organization.move_many_relative(
                    moving,
                    &target.target,
                    target.position == SidebarOrganizationDropPosition::After,
                    &session_projects,
                )
            }
            SidebarOrganizationDropPosition::Into => match &target.target {
                SidebarOrganizationItem::Folder(folder_id) => self
                    .ui_state
                    .sidebar
                    .organization
                    .move_many_into(moving, folder_id, &session_projects),
                SidebarOrganizationItem::Project(_)
                | SidebarOrganizationItem::Session(_)
                | SidebarOrganizationItem::Group(_) => false,
            },
        };

        // Root Project/Session order predates organization folders and remains
        // the compatibility source for flat sidebar ordering.
        let legacy_order_changed = match (&target.target, target.position) {
            (
                SidebarOrganizationItem::Project(target_id),
                SidebarOrganizationDropPosition::Before | SidebarOrganizationDropPosition::After,
            ) if moving
                .iter()
                .all(|item| matches!(item, SidebarOrganizationItem::Project(_))) =>
            {
                let original_order = self.ui_state.sidebar.project_order.clone();
                let project_ids = self
                    .workspaces
                    .iter()
                    .map(|(project, _)| project.id.as_str().to_string())
                    .collect::<Vec<_>>();
                complete_string_order(&mut self.ui_state.sidebar.project_order, project_ids);
                let moving_ids = moving
                    .iter()
                    .filter_map(|item| match item {
                        SidebarOrganizationItem::Project(id) => Some(id.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let _ = move_strings_relative(
                    &mut self.ui_state.sidebar.project_order,
                    &moving_ids,
                    target_id,
                    target.position == SidebarOrganizationDropPosition::After,
                );
                self.ui_state.sidebar.project_order != original_order
            }
            (
                SidebarOrganizationItem::Session(target_id),
                SidebarOrganizationDropPosition::Before | SidebarOrganizationDropPosition::After,
            ) if moving
                .iter()
                .all(|item| matches!(item, SidebarOrganizationItem::Session(_))) =>
            {
                let original_order = self.sidebar_state.row_order.clone();
                // Re-snapshot the manual band to the order the user currently
                // sees before applying the move; appending missing sessions to
                // the tail of a stale band instead would demote the visible
                // top cluster (often the running sessions) to the bottom of
                // the sidebar.
                self.sidebar_state.row_order = self
                    .ordered_sidebar_session_projects()
                    .into_iter()
                    .map(|(session_id, _)| session_id)
                    .collect::<Vec<_>>();
                let moving_ids = moving
                    .iter()
                    .filter_map(|item| match item {
                        SidebarOrganizationItem::Session(id) => Some(id.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let _ = move_strings_relative(
                    &mut self.sidebar_state.row_order,
                    &moving_ids,
                    target_id,
                    target.position == SidebarOrganizationDropPosition::After,
                );
                let changed = self.sidebar_state.row_order != original_order
                    || self.ui_state.sidebar.session_order != self.sidebar_state.row_order;
                self.ui_state.sidebar.session_order = self.sidebar_state.row_order.clone();
                if changed {
                    self.ui_state.sidebar.session_order_anchored_at_ms = unix_timestamp_ms();
                    // A drop is a manual arrangement. A field sort would undo
                    // it on the next projection, so the drop also chooses the
                    // manual order the reader just produced.
                    self.ui_state.sidebar.session_sort = SidebarSessionSort::Manual;
                }
                changed
            }
            _ => false,
        };

        if organization_changed || legacy_order_changed {
            self.queue_ui_state();
            self.invalidate_sidebar_projection_cache();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                    items: moving.iter().map(remote_sidebar_item_ref).collect(),
                    anchor: Some(remote_sidebar_item_ref(&target.target)),
                    position: remote_sidebar_drop_position(target.position),
                    project_id: None,
                },
                cx,
            );
        }
        cx.notify();
        true
    }

    #[cfg(test)]
    pub(in crate::app) fn sidebar_organization_drop_position(
        &self,
        target: &SidebarOrganizationItem,
        cx: &App,
    ) -> Option<SidebarOrganizationDropPosition> {
        let runtime_id = self.active_sidebar_runtime_id();
        self.sidebar_organization_drop_position_for_runtime(&runtime_id, target, cx)
    }

    pub(in crate::app) fn sidebar_organization_drop_position_for_runtime(
        &self,
        runtime_id: &str,
        target: &SidebarOrganizationItem,
        cx: &App,
    ) -> Option<SidebarOrganizationDropPosition> {
        cx.has_active_drag()
            .then_some(self.sidebar_organization_drop_target.as_ref())
            .flatten()
            .filter(|drop_target| {
                drop_target.runtime_id == runtime_id && &drop_target.target == target
            })
            .map(|drop_target| drop_target.position)
    }

    #[cfg(test)]
    pub(in crate::app) fn sidebar_organization_root_drop_active(
        &self,
        scope: &SidebarOrganizationScope,
        cx: &App,
    ) -> bool {
        let runtime_id = self.active_sidebar_runtime_id();
        self.sidebar_organization_root_drop_active_for_runtime(&runtime_id, scope, cx)
    }

    pub(in crate::app) fn sidebar_organization_root_drop_active_for_runtime(
        &self,
        runtime_id: &str,
        scope: &SidebarOrganizationScope,
        cx: &App,
    ) -> bool {
        cx.has_active_drag()
            && self
                .sidebar_organization_root_drop_target
                .as_ref()
                .is_some_and(|(target_rt, _, target_scope)| {
                    target_rt == runtime_id && target_scope == scope
                })
    }

    pub(in crate::app) fn clear_sidebar_drag_targets(&mut self) -> bool {
        self.sidebar_organization_drop_target.take().is_some()
            | self.sidebar_organization_root_drop_target.take().is_some()
            | self.sidebar_session_drop_target.take().is_some()
            | self.sidebar_project_drop_target.take().is_some()
            | self.sidebar_runtime_drop_target.take().is_some()
            | self.sidebar_runtime_dragging_id.take().is_some()
            | self.sidebar_top_nav_drop_target.take().is_some()
            | self.sidebar_top_nav_dragging_item.take().is_some()
    }

    pub(in crate::app) fn start_sidebar_workspace_drag(
        &mut self,
        drag: &SidebarWorkspaceDrag,
        cursor_offset_y: f32,
        cx: &mut Context<Self>,
    ) {
        self.session_group_tab_removal_active = false;
        let groups = self.sidebar_workspace_groups_for_runtime(&drag.source_runtime_id, "");
        let Some(group) = groups
            .iter()
            .find(|group| group.project.id.as_str() == drag.project_id)
        else {
            return;
        };
        let original_ids = group
            .workspaces
            .iter()
            .map(|workspace| workspace.workspace.id.as_str().to_string())
            .collect::<Vec<_>>();
        if !original_ids.iter().any(|id| id == &drag.workspace_id) {
            return;
        }
        let initial_target = reorder_target_from_cursor_offset(
            &original_ids,
            &drag.workspace_id,
            cursor_offset_y,
            SIDEBAR_WORKSPACE_ROW_HEIGHT,
            SIDEBAR_WORKSPACE_REORDER_GAP,
        )
        .filter(|(target_id, _)| target_id != &drag.workspace_id);
        let preview_ids = initial_target
            .as_ref()
            .map(|(target_id, after)| {
                reordered_string_ids_many(
                    &original_ids,
                    std::slice::from_ref(&drag.workspace_id),
                    target_id,
                    *after,
                )
            })
            .unwrap_or_else(|| original_ids.clone());
        self.sidebar_workspace_drag_state = Some(SidebarWorkspaceDragState {
            runtime_id: drag.source_runtime_id.clone(),
            workspace_id: drag.workspace_id.clone(),
            project_id: drag.project_id.clone(),
            original_ids,
            preview_ids,
        });
        self.sidebar_workspace_drop_target =
            initial_target.map(|(workspace_id, after)| SidebarWorkspaceDropTarget {
                runtime_id: drag.source_runtime_id.clone(),
                workspace_id,
                after,
            });
        self.sidebar_project_drop_target = None;
        self.sidebar_session_drop_target = None;
        self.sidebar_organization_drop_target = None;
        self.sidebar_organization_root_drop_target = None;
        cx.notify();
    }

    pub(in crate::app) fn preview_sidebar_workspace_reorder(
        &mut self,
        drag: &SidebarWorkspaceDrag,
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let next_target = SidebarWorkspaceDropTarget {
            runtime_id: drag.source_runtime_id.clone(),
            workspace_id: target_id.to_string(),
            after,
        };
        if self.sidebar_workspace_drop_target.as_ref() == Some(&next_target) {
            return;
        }
        let Some(state) = self.sidebar_workspace_drag_state.as_mut().filter(|state| {
            state.runtime_id == drag.source_runtime_id
                && state.workspace_id == drag.workspace_id
                && state.project_id == drag.project_id
        }) else {
            return;
        };
        state.preview_ids = reordered_string_ids_many(
            &state.original_ids,
            std::slice::from_ref(&drag.workspace_id),
            target_id,
            after,
        );
        self.sidebar_workspace_drop_target = Some(next_target);
        cx.notify();
    }

    pub(in crate::app) fn finish_sidebar_workspace_drag(
        &mut self,
        project_id: &str,
        workspace_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .sidebar_workspace_drag_state
            .take()
            .filter(|state| state.project_id == project_id && state.workspace_id == workspace_id)
        else {
            return;
        };
        let direct_target = self
            .sidebar_workspace_drop_target
            .take()
            .filter(|target| target.runtime_id == state.runtime_id);
        let fallback_target = direct_target
            .map(|target| (target.workspace_id, target.after))
            .or_else(|| {
                reorder_target_from_preview_many(
                    &state.original_ids,
                    &state.preview_ids,
                    std::slice::from_ref(&state.workspace_id),
                )
            });
        if let Some((target_id, after)) = fallback_target {
            if state.runtime_id != self.active_sidebar_runtime_id() {
                let _ = self.enqueue_sidebar_mutation_for_runtime(
                    &state.runtime_id,
                    vibex_core::RemoteSidebarOrganizationMutation::MoveWorkspaces {
                        project_id: project_id.to_string(),
                        workspace_ids: vec![state.workspace_id],
                        anchor_workspace_id: Some(target_id),
                        position: if after {
                            vibex_core::RemoteSidebarDropPosition::After
                        } else {
                            vibex_core::RemoteSidebarDropPosition::Before
                        },
                    },
                    cx,
                );
                cx.notify();
                return;
            }
            self.move_workspace_order_relative(
                project_id,
                &state.workspace_id,
                &target_id,
                after,
                cx,
            );
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn move_workspace_order_relative(
        &mut self,
        project_id: &str,
        moving_id: &str,
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let ids = self
            .sidebar_workspace_groups("")
            .iter()
            .find(|group| group.project.id.as_str() == project_id)
            .map(|group| {
                group
                    .workspaces
                    .iter()
                    .map(|workspace| workspace.workspace.id.as_str().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return;
        }
        let order = self
            .ui_state
            .sidebar
            .workspace_order
            .entry(project_id.to_string())
            .or_default();
        complete_string_order(order, ids);
        if move_string_relative(order, moving_id, target_id, after) {
            self.queue_ui_state();
            self.invalidate_sidebar_projection_cache();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::MoveWorkspaces {
                    project_id: project_id.to_string(),
                    workspace_ids: vec![moving_id.to_string()],
                    anchor_workspace_id: Some(target_id.to_string()),
                    position: if after {
                        vibex_core::RemoteSidebarDropPosition::After
                    } else {
                        vibex_core::RemoteSidebarDropPosition::Before
                    },
                },
                cx,
            );
            cx.notify();
        }
    }

    pub(in crate::app) fn start_sidebar_project_drag(
        &mut self,
        drag: &SidebarProjectDrag,
        cursor_offset_y: f32,
        source_was_collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        self.session_group_tab_removal_active = false;
        let is_focal = drag.source_runtime_id == self.active_sidebar_runtime_id();
        let project_id = drag.project_id.as_str();
        if is_focal
            && !self
                .sidebar_move_selected_items
                .contains(&SidebarOrganizationItem::Project(project_id.to_string()))
        {
            self.update_sidebar_move_selection(
                SidebarOrganizationItem::Project(project_id.to_string()),
                false,
                false,
                cx,
            );
        }
        let groups = self.sidebar_workspace_groups_for_runtime(&drag.source_runtime_id, "");
        let org_view = self.sidebar_organization_view_for_runtime(&drag.source_runtime_id);
        let moving = drag
            .project_ids
            .iter()
            .cloned()
            .map(SidebarOrganizationItem::Project)
            .collect::<Vec<_>>();
        let primary = SidebarOrganizationItem::Project(project_id.to_string());
        let parent = org_view.organization.parent_of(&primary);
        let project_ids_in_groups = groups
            .iter()
            .map(|group| group.project.id.as_str().to_string())
            .collect::<Vec<_>>();
        let sibling_items = sidebar_root_items(
            &org_view.organization,
            &project_ids_in_groups,
            parent.as_deref(),
        );
        let flat_preview_enabled = sibling_items
            .iter()
            .all(|item| matches!(item, SidebarOrganizationItem::Project(_)));
        let original_ids = sibling_items
            .into_iter()
            .filter_map(|item| match item {
                SidebarOrganizationItem::Project(id) => Some(id),
                SidebarOrganizationItem::Folder(_)
                | SidebarOrganizationItem::Session(_)
                | SidebarOrganizationItem::Group(_) => None,
            })
            .collect::<Vec<_>>();
        if !original_ids.iter().any(|id| id == project_id) {
            return;
        }
        let flat_preview_enabled = flat_preview_enabled
            && drag
                .project_ids
                .iter()
                .all(|project_id| original_ids.contains(project_id));
        let initial_target = if source_was_collapsed {
            reorder_target_from_cursor_offset(
                &original_ids,
                project_id,
                cursor_offset_y,
                SIDEBAR_REORDER_ROW_HEIGHT,
                SIDEBAR_PROJECT_REORDER_GAP,
            )
        } else {
            let moving_index = original_ids.iter().position(|id| id == project_id);
            let displacement = cursor_offset_y - SIDEBAR_REORDER_ROW_HEIGHT / 2.0;
            let index_delta = if displacement > SIDEBAR_REORDER_ROW_HEIGHT {
                1
            } else if displacement < -SIDEBAR_REORDER_ROW_HEIGHT {
                -1
            } else {
                0
            };
            moving_index.and_then(|moving_index| {
                let target_index = moving_index
                    .saturating_add_signed(index_delta)
                    .min(original_ids.len().saturating_sub(1));
                (target_index != moving_index).then(|| {
                    (
                        original_ids[target_index].clone(),
                        target_index > moving_index,
                    )
                })
            })
        }
        .filter(|(target_id, _)| !drag.project_ids.contains(target_id));
        let preview_ids = initial_target
            .as_ref()
            .map(|(target_id, after)| {
                reordered_string_ids_many(&original_ids, &drag.project_ids, target_id, *after)
            })
            .unwrap_or_else(|| original_ids.clone());
        self.sidebar_project_drag_state = Some(SidebarProjectDragState {
            runtime_id: drag.source_runtime_id.clone(),
            project_id: project_id.to_string(),
            project_ids: drag.project_ids.clone(),
            preview_ids,
            original_ids,
            flat_preview_enabled,
        });
        self.sidebar_project_drop_target =
            initial_target.map(|(project_id, after)| SidebarProjectDropTarget {
                runtime_id: drag.source_runtime_id.clone(),
                project_id,
                after,
            });
        self.sidebar_organization_drop_target = None;
        self.sidebar_organization_root_drop_target = None;
        if let Some(target) = self.sidebar_project_drop_target.clone() {
            self.set_sidebar_organization_drop_target_for_runtime(
                drag.source_runtime_id.clone(),
                moving,
                SidebarOrganizationItem::Project(target.project_id),
                if target.after {
                    SidebarOrganizationDropPosition::After
                } else {
                    SidebarOrganizationDropPosition::Before
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn preview_sidebar_project_reorder(
        &mut self,
        drag: &SidebarProjectDrag,
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let next_target = SidebarProjectDropTarget {
            runtime_id: drag.source_runtime_id.clone(),
            project_id: target_id.to_string(),
            after,
        };
        let target_changed = self.sidebar_project_drop_target.as_ref() != Some(&next_target);
        if !target_changed && self.sidebar_organization_root_drop_target.is_none() {
            return;
        }
        let preview_changed = {
            let Some(state) = self.sidebar_project_drag_state.as_mut().filter(|state| {
                state.runtime_id == drag.source_runtime_id
                    && state.project_id == drag.project_id
                    && state.project_ids == drag.project_ids
            }) else {
                return;
            };
            let next_ids =
                reordered_string_ids_many(&state.original_ids, &drag.project_ids, target_id, after);
            let changed = state.preview_ids != next_ids;
            if changed {
                state.preview_ids = next_ids;
            }
            changed
        };
        self.sidebar_project_drop_target = Some(next_target);
        self.set_sidebar_organization_drop_target_for_runtime(
            drag.source_runtime_id.clone(),
            drag.project_ids
                .iter()
                .cloned()
                .map(SidebarOrganizationItem::Project)
                .collect(),
            SidebarOrganizationItem::Project(target_id.to_string()),
            if after {
                SidebarOrganizationDropPosition::After
            } else {
                SidebarOrganizationDropPosition::Before
            },
            cx,
        );
        if target_changed || preview_changed {
            cx.notify();
        }
    }

    pub(in crate::app) fn finish_sidebar_project_drag(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let valid_drag = self
            .sidebar_project_drag_state
            .as_ref()
            .is_some_and(|state| state.project_id == project_id);
        if !valid_drag {
            return;
        }
        let direct_target = self.sidebar_project_drop_target.take();
        let state = self
            .sidebar_project_drag_state
            .take()
            .expect("validated sidebar project drag state above");
        let direct_target = direct_target.filter(|target| target.runtime_id == state.runtime_id);
        let moving = state
            .project_ids
            .iter()
            .cloned()
            .map(SidebarOrganizationItem::Project)
            .collect::<Vec<_>>();
        if self.apply_sidebar_organization_drop_for_runtime(&state.runtime_id, &moving, cx) {
            return;
        }
        let fallback_target = direct_target
            .map(|target| (target.project_id, target.after))
            .or_else(|| {
                reorder_target_from_preview_many(
                    &state.original_ids,
                    &state.preview_ids,
                    &state.project_ids,
                )
            });
        if let Some((target_id, after)) = fallback_target {
            if state.runtime_id != self.active_sidebar_runtime_id() {
                let _ = self.enqueue_sidebar_mutation_for_runtime(
                    &state.runtime_id,
                    vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                        items: moving.iter().map(remote_sidebar_item_ref).collect(),
                        anchor: Some(vibex_core::RemoteSidebarItemRef {
                            kind: vibex_core::RemoteSidebarItemKind::Project,
                            id: target_id,
                        }),
                        position: if after {
                            vibex_core::RemoteSidebarDropPosition::After
                        } else {
                            vibex_core::RemoteSidebarDropPosition::Before
                        },
                        project_id: None,
                    },
                    cx,
                );
                cx.notify();
                return;
            }
            self.move_project_order_relative(&state.project_ids, &target_id, after, cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn start_sidebar_session_drag(
        &mut self,
        drag: &SidebarSessionDrag,
        cursor_offset_y: f32,
        cx: &mut Context<Self>,
    ) {
        // A new drag owns the sidebar's drop affordances; a tab drag that ended
        // somewhere else must not keep claiming them.
        self.session_group_tab_removal_active = false;
        let is_focal = drag.source_runtime_id == self.active_sidebar_runtime_id();
        let primary = SidebarOrganizationItem::Session(drag.session_id.as_str().to_string());
        // A drag carries the rows the sidebar paints as part of the selection,
        // so a drag that starts on one of them keeps the rest of it. A drag that
        // starts anywhere else carries that row alone (`sidebar_drag_items`) and
        // leaves the selection untouched: the pointer only has to slip past the
        // drag threshold for the click the user meant to become a drag, and a
        // one-row selection written here would leave the session that is still
        // open wearing a second selected wash next to the row that was pressed.
        if is_focal
            && !self.sidebar_move_selected_items.contains(&primary)
            && self.sidebar_row_is_move_selected(&primary)
        {
            // The current session's row is painted like a move-selected row
            // without being in the set, so the row itself has to join it: the
            // drag carries exactly the rows the user sees highlighted.
            self.sidebar_move_selected_items.insert(primary.clone());
            self.sidebar_move_selection_anchor = Some(primary.clone());
            cx.notify();
        }
        let groups = self.sidebar_workspace_groups_for_runtime(&drag.source_runtime_id, "");
        let org_view = self.sidebar_organization_view_for_runtime(&drag.source_runtime_id);
        let moving = drag
            .session_ids
            .iter()
            .cloned()
            .map(SidebarOrganizationItem::Session)
            .collect::<Vec<_>>();
        let parent = org_view.organization.parent_of(&primary);
        // A member row is painted by its group, so the rows it reorders are the
        // group's members: the placement band behind it is not the list the user
        // sees, and a preview computed from it would move rows that are not on
        // screen. The group's members are always contiguous siblings, so the
        // whole band is flat.
        let group_band = drag.group_id.as_deref().and_then(|group_id| {
            org_view
                .organization
                .group(group_id)
                .filter(|group| group.contains(drag.session_id.as_str()))
                .map(|group| group.member_session_ids.clone())
        });
        let (mut original_ids, flat_preview_enabled) = if let Some(member_ids) = group_band {
            (member_ids, true)
        } else if parent.is_some() {
            groups
                .iter()
                .find(|group| group.project.id.as_str() == drag.project_id)
                .map(|group| {
                    let session_ids = group
                        .compact_sessions
                        .iter()
                        .map(|session| session.id.as_str().to_string())
                        .collect::<Vec<_>>();
                    let sibling_items = sidebar_project_items_with_sort(
                        &org_view.organization,
                        &drag.project_id,
                        &session_ids,
                        &org_view.pinned_session_ids,
                        parent.as_deref(),
                        self.ui_state.sidebar.session_sort,
                    );
                    let flat_preview_enabled = sibling_items
                        .iter()
                        .all(|item| !matches!(item, SidebarOrganizationItem::Folder(_)));
                    let ids = sibling_items
                        .into_iter()
                        .filter_map(|item| match item {
                            SidebarOrganizationItem::Session(id)
                                if org_view.pinned_session_ids.contains(&id) == drag.pinned =>
                            {
                                Some(id)
                            }
                            SidebarOrganizationItem::Folder(_)
                            | SidebarOrganizationItem::Project(_)
                            | SidebarOrganizationItem::Session(_)
                            | SidebarOrganizationItem::Group(_) => None,
                        })
                        .collect::<Vec<_>>();
                    (ids, flat_preview_enabled)
                })
                .unwrap_or_default()
        } else {
            let ids = groups
                .iter()
                .flat_map(|group| &group.workspaces)
                // A projection may merge workspace aliases that share the same
                // checkout. The session's persisted workspace id can therefore
                // differ from the canonical row id used by the projection.
                .find(|workspace| {
                    workspace.workspace.id.as_str() == drag.workspace_id
                        || workspace
                            .sessions
                            .iter()
                            .any(|session| session.id == drag.session_id)
                })
                .map(|workspace| {
                    workspace
                        .sessions
                        .iter()
                        .filter(|session| {
                            org_view
                                .organization
                                .parent_of(&SidebarOrganizationItem::Session(
                                    session.id.as_str().to_string(),
                                ))
                                .is_none()
                        })
                        .filter(|session| {
                            org_view.pinned_session_ids.contains(session.id.as_str()) == drag.pinned
                        })
                        .map(|session| session.id.as_str().to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let flat_preview_enabled =
                if self.ui_state.sidebar.hierarchy_mode == SidebarHierarchyMode::Detailed {
                    true
                } else {
                    groups
                        .iter()
                        .find(|group| group.project.id.as_str() == drag.project_id)
                        .is_none_or(|group| {
                            let session_ids = group
                                .compact_sessions
                                .iter()
                                .map(|session| session.id.as_str().to_string())
                                .collect::<Vec<_>>();
                            sidebar_project_items_with_sort(
                                &org_view.organization,
                                &drag.project_id,
                                &session_ids,
                                &org_view.pinned_session_ids,
                                None,
                                self.ui_state.sidebar.session_sort,
                            )
                            .iter()
                            .all(|item| !matches!(item, SidebarOrganizationItem::Folder(_)))
                        })
                };
            (ids, flat_preview_enabled)
        };
        if !original_ids.iter().any(|id| id == drag.session_id.as_str()) {
            // The sibling order can be missing the row the drag started on: a
            // group paints its members from the group, and the placement tree
            // does not list a session whose placement sits in a collapsed
            // folder. Returning here would drop the drag on the floor, and the
            // drop is what takes the session out of its group.
            original_ids.push(drag.session_id.as_str().to_string());
        }
        let flat_preview_enabled = flat_preview_enabled
            && drag
                .session_ids
                .iter()
                .all(|session_id| original_ids.contains(session_id));
        let initial_target = reorder_target_from_cursor_offset(
            &original_ids,
            drag.session_id.as_str(),
            cursor_offset_y,
            SIDEBAR_REORDER_ROW_HEIGHT,
            SIDEBAR_SESSION_REORDER_GAP,
        )
        .filter(|(target_id, _)| !drag.session_ids.contains(target_id));
        let preview_ids = initial_target
            .as_ref()
            .map(|(target_id, after)| {
                reordered_string_ids_many(&original_ids, &drag.session_ids, target_id, *after)
            })
            .unwrap_or_else(|| original_ids.clone());
        self.sidebar_session_drag_state = Some(SidebarSessionDragState {
            runtime_id: drag.source_runtime_id.clone(),
            workspace_id: drag.workspace_id.clone(),
            project_id: drag.project_id.clone(),
            session_id: drag.session_id.clone(),
            session_ids: drag.session_ids.clone(),
            preview_ids,
            original_ids,
            flat_preview_enabled,
            group_id: drag.group_id.clone(),
        });
        self.sidebar_session_drop_target = initial_target.and_then(|(session_id, after)| {
            VibexSessionId::parse(session_id)
                .ok()
                .map(|session_id| SidebarSessionDropTarget {
                    runtime_id: drag.source_runtime_id.clone(),
                    session_id,
                    after,
                })
        });
        self.sidebar_organization_drop_target = None;
        self.sidebar_organization_root_drop_target = None;
        if let Some(target) = self.sidebar_session_drop_target.clone() {
            self.set_sidebar_organization_drop_target_for_runtime(
                drag.source_runtime_id.clone(),
                moving,
                SidebarOrganizationItem::Session(target.session_id.as_str().to_string()),
                if target.after {
                    SidebarOrganizationDropPosition::After
                } else {
                    SidebarOrganizationDropPosition::Before
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn preview_sidebar_session_reorder(
        &mut self,
        drag: &SidebarSessionDrag,
        target_id: &VibexSessionId,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let next_target = SidebarSessionDropTarget {
            runtime_id: drag.source_runtime_id.clone(),
            session_id: target_id.clone(),
            after,
        };
        let target_changed = self.sidebar_session_drop_target.as_ref() != Some(&next_target);
        if !target_changed && self.sidebar_organization_root_drop_target.is_none() {
            return;
        }
        let preview_changed = {
            let Some(state) = self.sidebar_session_drag_state.as_mut().filter(|state| {
                state.runtime_id == drag.source_runtime_id
                    && state.project_id == drag.project_id
                    && state.session_id == drag.session_id
                    && state.session_ids == drag.session_ids
            }) else {
                return;
            };
            let next_ids = reordered_string_ids_many(
                &state.original_ids,
                &drag.session_ids,
                target_id.as_str(),
                after,
            );
            let changed = state.preview_ids != next_ids;
            if changed {
                state.preview_ids = next_ids;
            }
            changed
        };
        self.sidebar_session_drop_target = Some(next_target);
        self.set_sidebar_organization_drop_target_for_runtime(
            drag.source_runtime_id.clone(),
            drag.session_ids
                .iter()
                .cloned()
                .map(SidebarOrganizationItem::Session)
                .collect(),
            SidebarOrganizationItem::Session(target_id.as_str().to_string()),
            if after {
                SidebarOrganizationDropPosition::After
            } else {
                SidebarOrganizationDropPosition::Before
            },
            cx,
        );
        if target_changed || preview_changed {
            cx.notify();
        }
    }

    pub(in crate::app) fn finish_sidebar_session_drag(
        &mut self,
        workspace_id: &str,
        session_id: &VibexSessionId,
        landed_on: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let valid_drag = self
            .sidebar_session_drag_state
            .as_ref()
            .is_some_and(|state| {
                state.workspace_id == workspace_id && state.session_id == *session_id
            });
        if !valid_drag {
            return;
        }
        let direct_target = self.sidebar_session_drop_target.take();
        let state = self
            .sidebar_session_drag_state
            .take()
            .expect("validated sidebar session drag state above");
        let direct_target = direct_target.filter(|target| target.runtime_id == state.runtime_id);
        let is_focal = state.runtime_id == self.active_sidebar_runtime_id();
        // GPUI turns a press into a drag as soon as the pointer slips past its
        // drag threshold, and the click that would have selected the row never
        // arrives afterwards. A drag that carried the row it started on alone,
        // engaged no target and released on that same row was that click, so it
        // is finished here: otherwise the row the user pressed stays unselected.
        // A drag carrying a multi-selection is never finished as a click — a
        // slip on one of its rows must not tear the selection apart.
        let incidental_click = state.session_ids.len() == 1
            && state
                .session_ids
                .first()
                .is_some_and(|id| id.as_str() == state.session_id.as_str())
            && direct_target.is_none()
            && landed_on == Some(state.session_id.as_str())
            && state.preview_ids == state.original_ids
            && self.sidebar_organization_drop_target.is_none()
            && self.sidebar_organization_root_drop_target.is_none();
        if incidental_click {
            if is_focal {
                self.select_session(state.session_id.clone(), cx);
            } else {
                self.select_scoped_session(state.runtime_id.clone(), state.session_id.clone(), cx);
            }
            return;
        }
        let moving = state
            .session_ids
            .iter()
            .cloned()
            .map(SidebarOrganizationItem::Session)
            .collect::<Vec<_>>();
        // The row the pointer released on decides which group keeps the
        // sessions, not the last row the pointer happened to hover: a drop on
        // one of the dragged rows themselves never updates the hover target, so
        // reading it there kept a member of the group the sessions just left and
        // turned "leave the group" into a no-op join.
        let org_view = self.sidebar_organization_view_for_runtime(&state.runtime_id);
        let keep_group = landed_on.and_then(|session_id| {
            org_view
                .organization
                .group_of_session(session_id)
                .map(str::to_string)
        });
        // A drop inside the group the row came from reorders it. The placement
        // move below answers "where does this session sit among the project's
        // rows", which is a different question from "where does it sit among the
        // sessions it shares a group with", and only the second one was asked.
        if state.group_id.is_some() && keep_group == state.group_id {
            let target = direct_target
                .map(|target| (target.session_id.as_str().to_string(), target.after))
                .or_else(|| {
                    reorder_target_from_preview_many(
                        &state.original_ids,
                        &state.preview_ids,
                        &state.session_ids,
                    )
                });
            self.sidebar_organization_drop_target = None;
            self.sidebar_organization_root_drop_target = None;
            if let Some((target_id, after)) = target {
                let group_id = state
                    .group_id
                    .as_deref()
                    .expect("a group-scoped drag carries its group");
                if is_focal {
                    self.reorder_group_members(group_id, &state.session_ids, &target_id, after, cx);
                } else {
                    self.reorder_group_members_for_runtime(
                        &state.runtime_id,
                        group_id,
                        &state.session_ids,
                        &target_id,
                        after,
                        cx,
                    );
                }
            } else {
                cx.notify();
            }
            return;
        }
        let group_ids = if is_focal {
            self.dragged_group_session_ids(&state.session_ids)
        } else {
            state.session_ids.clone()
        };
        if self.apply_sidebar_organization_drop_for_runtime(&state.runtime_id, &moving, cx) {
            if is_focal {
                self.apply_sidebar_session_group_drop(&group_ids, keep_group.as_deref(), cx);
            } else if let Some(group_id) = keep_group.as_deref() {
                self.add_sessions_to_group_for_runtime(&state.runtime_id, group_id, &group_ids, cx);
            } else {
                self.remove_sessions_from_groups_for_runtime(&state.runtime_id, &group_ids, cx);
            }
            return;
        }
        // A drag out of a group previews the group's own order, so the
        // placement band it would replay that preview against is not the list
        // the user was dragging in.
        let fallback_target = direct_target
            .map(|target| (target.session_id.as_str().to_string(), target.after))
            .or_else(|| {
                if state.group_id.is_some() {
                    return None;
                }
                reorder_target_from_preview_many(
                    &state.original_ids,
                    &state.preview_ids,
                    &state.session_ids,
                )
            });
        if let Some((target_id, after)) = fallback_target {
            if is_focal {
                self.move_session_order_relative(&state.session_ids, &target_id, after, cx);
                self.apply_sidebar_session_group_drop(&group_ids, keep_group.as_deref(), cx);
            } else {
                let _ = self.enqueue_sidebar_mutation_for_runtime(
                    &state.runtime_id,
                    vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                        items: moving.iter().map(remote_sidebar_item_ref).collect(),
                        anchor: Some(vibex_core::RemoteSidebarItemRef {
                            kind: vibex_core::RemoteSidebarItemKind::Session,
                            id: target_id,
                        }),
                        position: if after {
                            vibex_core::RemoteSidebarDropPosition::After
                        } else {
                            vibex_core::RemoteSidebarDropPosition::Before
                        },
                        project_id: None,
                    },
                    cx,
                );
                if let Some(group_id) = keep_group.as_deref() {
                    self.add_sessions_to_group_for_runtime(
                        &state.runtime_id,
                        group_id,
                        &group_ids,
                        cx,
                    );
                } else {
                    self.remove_sessions_from_groups_for_runtime(&state.runtime_id, &group_ids, cx);
                }
                cx.notify();
            }
        } else {
            cx.notify();
        }
    }

    /// Applies the group half of a session drop: sessions dropped inside a group
    /// join it, sessions dropped outside the group they came from leave it.
    ///
    /// A group lists its members under its own row and nowhere else, so the
    /// landing zone is the whole answer — there is no third case to weigh.
    pub(in crate::app) fn apply_sidebar_session_group_drop(
        &mut self,
        session_ids: &[String],
        keep_group_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        // A drop inside a group either joins it or is refused — a group holds
        // one Worktree — and neither outcome takes the sessions out of the
        // group they came from. Only a drop outside every group does that.
        if let Some(group_id) = keep_group_id {
            self.join_dragged_sessions_to_group(group_id, session_ids, cx);
            return;
        }
        self.release_dragged_sessions_from_groups(session_ids, cx);
    }

    /// Adds dragged sessions to the group the drop landed in.
    ///
    /// The group row is a small target, and a collapsed group shows nothing but
    /// that row, so a member row accepts the drop too: both mean "these sessions
    /// belong to this group". A group holds one Worktree, so a drop from another
    /// one is refused and leaves every session where it was.
    pub(in crate::app) fn join_dragged_sessions_to_group(
        &mut self,
        group_id: &str,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        let session_workspaces = self.sidebar_session_workspaces();
        if !self.ui_state.sidebar.organization.add_sessions_to_group(
            group_id,
            session_ids,
            &session_workspaces,
        ) {
            return;
        }
        self.ui_state
            .sidebar
            .organization
            .collapsed_group_ids
            .remove(group_id);
        self.sync_user_session_group(group_id);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.sync_remote_group_membership(group_id, cx);
        cx.notify();
    }

    /// The sessions a drop applies to the group it joins or leaves.
    ///
    /// The drag payload is captured when the row renders, so it can be older
    /// than the selection on screen; the drop is the moment that matters. Every
    /// selected session of the primary's project belongs to this drag, and the
    /// primary has to be one of the rows the sidebar paints as selected —
    /// otherwise the drag carries the row it started on alone, and a selection
    /// the user made elsewhere can never follow a row it never covered.
    pub(in crate::app) fn dragged_group_session_ids(
        &mut self,
        payload_ids: &[String],
    ) -> Vec<String> {
        let Some(primary) = payload_ids.first() else {
            return Vec::new();
        };
        let primary_item = SidebarOrganizationItem::Session(primary.clone());
        if !self.sidebar_row_is_move_selected(&primary_item) {
            return payload_ids.to_vec();
        }
        let groups = self.sidebar_filtered_groups();
        let project_scopes = self.sidebar_row_scopes(&groups);
        let mut ids = payload_ids
            .iter()
            .filter(|session_id| !self.sidebar_session_is_delegated_child(session_id))
            .cloned()
            .collect::<Vec<_>>();
        for selected in self.sidebar_move_selection_items() {
            let SidebarOrganizationItem::Session(session_id) = &selected else {
                continue;
            };
            if !ids.iter().any(|id| id == session_id)
                && !self.sidebar_session_is_delegated_child(session_id)
                && self.sidebar_move_selection_scope_matches(
                    &project_scopes,
                    &primary_item,
                    &selected,
                )
            {
                ids.push(session_id.clone());
            }
        }
        ids
    }

    /// Takes dragged sessions out of whatever group holds them.
    ///
    /// Dropping a member row outside its group is the drag path for "leave the
    /// session group", so it runs after the drop resolved rather than as part of
    /// the organization move: the placement move says where the row lands, this
    /// says which group it stops belonging to.
    pub(in crate::app) fn release_dragged_sessions_from_groups(
        &mut self,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        let mut leaving: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for session_id in session_ids {
            let Some(group_id) = self
                .ui_state
                .sidebar
                .organization
                .group_of_session(session_id)
            else {
                continue;
            };
            leaving
                .entry(group_id.to_string())
                .or_default()
                .push(session_id.clone());
        }
        let mut changed_groups = Vec::new();
        for (group_id, members) in leaving {
            if self
                .ui_state
                .sidebar
                .organization
                .remove_sessions_from_group(&group_id, &members)
            {
                self.release_group_session_views(&members);
                self.sync_user_session_group(&group_id);
                changed_groups.push(group_id);
            }
        }
        if !changed_groups.is_empty() {
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            for group_id in changed_groups {
                self.sync_remote_group_membership(&group_id, cx);
            }
            cx.notify();
        }
    }

    /// The rows a drag that starts on a group member carries.
    ///
    /// A group paints its own members and nothing else, so the rows a member
    /// drag can reorder are the member rows the sidebar paints as selected, in
    /// the group's own order. A selection reaching outside the group cannot be
    /// reordered inside it, and the drag carries the part of it the group's
    /// order speaks for instead. A member the group paints as a child session is
    /// left out: that row is not a drag source, so nothing carries it.
    pub(in crate::app) fn sidebar_group_drag_session_ids(
        &self,
        group_id: &str,
        session_id: &str,
    ) -> Vec<String> {
        let row_alone = vec![session_id.to_string()];
        if !self
            .sidebar_row_is_move_selected(&SidebarOrganizationItem::Session(session_id.to_string()))
        {
            return row_alone;
        }
        let Some(members) = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return row_alone;
        };
        let selected = self.sidebar_move_selection_items();
        let ids = members
            .into_iter()
            .filter(|id| selected.contains(&SidebarOrganizationItem::Session(id.clone())))
            .filter(|id| !self.sidebar_session_is_delegated_child(id))
            .collect::<Vec<_>>();
        if ids.iter().any(|id| id == session_id) {
            ids
        } else {
            row_alone
        }
    }

    /// Reorders the members of one group, which is the order its rows paint in.
    ///
    /// The placement tree says where a session sits among the project's rows;
    /// this says where it sits among the sessions it shares a group with. Both
    /// survive the gesture — a member that later leaves the group returns to the
    /// project band it was already filed in.
    pub(in crate::app) fn reorder_group_members(
        &mut self,
        group_id: &str,
        moving_ids: &[String],
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        if !self
            .ui_state
            .sidebar
            .organization
            .reorder_group_members(group_id, moving_ids, target_id, after)
        {
            cx.notify();
            return;
        }
        self.sync_user_session_group(group_id);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.sync_remote_group_membership(group_id, cx);
        cx.notify();
    }

    pub(in crate::app) fn start_sidebar_folder_drag(
        &mut self,
        drag: &SidebarFolderDrag,
        cx: &mut Context<Self>,
    ) {
        self.session_group_tab_removal_active = false;
        let org_view = self.sidebar_organization_view_for_runtime(&drag.source_runtime_id);
        if org_view.organization.folder_scope(&drag.folder_id) != Some(drag.scope.clone()) {
            return;
        }
        self.sidebar_folder_drag_state = Some(SidebarFolderDragState {
            runtime_id: drag.source_runtime_id.clone(),
            folder_id: drag.folder_id.clone(),
            scope: drag.scope.clone(),
        });
        self.sidebar_organization_drop_target = None;
        self.sidebar_organization_root_drop_target = None;
        cx.notify();
    }

    pub(in crate::app) fn finish_sidebar_folder_drag(
        &mut self,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .sidebar_folder_drag_state
            .take()
            .filter(|state| state.folder_id == folder_id)
        else {
            return;
        };
        let moving = [SidebarOrganizationItem::Folder(folder_id.to_string())];
        let _ = self.apply_sidebar_organization_drop_for_runtime(&state.runtime_id, &moving, cx);
        cx.notify();
    }

    pub(in crate::app) fn start_sidebar_group_drag(
        &mut self,
        drag: &SidebarGroupDrag,
        cx: &mut Context<Self>,
    ) {
        self.session_group_tab_removal_active = false;
        let org_view = self.sidebar_organization_view_for_runtime(&drag.source_runtime_id);
        let Some(scope) = org_view.organization.group_scope(&drag.group_id) else {
            return;
        };
        self.sidebar_group_drag_state = Some(SidebarGroupDragState {
            runtime_id: drag.source_runtime_id.clone(),
            group_id: drag.group_id.clone(),
            scope,
        });
        cx.notify();
    }

    pub(in crate::app) fn finish_sidebar_group_drag(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .sidebar_group_drag_state
            .take()
            .filter(|state| state.group_id == group_id)
        else {
            return;
        };
        let moving = [SidebarOrganizationItem::Group(group_id.to_string())];
        let _ = self.apply_sidebar_organization_drop_for_runtime(&state.runtime_id, &moving, cx);
        cx.notify();
    }

    /// Drops dragged sessions into a group.
    ///
    /// A group is single-Worktree, so a drag from another Worktree is refused
    /// with an explicit message rather than silently splitting the group.
    pub(in crate::app) fn finish_sidebar_session_drag_into_group(
        &mut self,
        drag_workspace_id: &str,
        session_ids: &[String],
        group_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runtime_id = self.active_sidebar_runtime_id();
        self.finish_sidebar_session_drag_into_group_for_runtime(
            &runtime_id,
            &runtime_id,
            drag_workspace_id,
            session_ids,
            group_id,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn finish_sidebar_session_drag_into_group_for_runtime(
        &mut self,
        source_runtime_id: &str,
        target_runtime_id: &str,
        drag_workspace_id: &str,
        session_ids: &[String],
        group_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source_runtime_id != target_runtime_id {
            self.sidebar_session_drag_state = None;
            return;
        }
        let org_view = self.sidebar_organization_view_for_runtime(target_runtime_id);
        let Some(group) = org_view.organization.group(group_id).cloned() else {
            return;
        };
        self.sidebar_session_drag_state = None;
        if group.workspace_id != drag_workspace_id {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Error,
                    self.strings().sidebar_group_other_worktree,
                ),
                cx,
            );
            cx.notify();
            return;
        }
        if target_runtime_id == self.active_sidebar_runtime_id() {
            let session_ids = self.dragged_group_session_ids(session_ids);
            self.add_sessions_to_group_from_menu(group_id, &session_ids, cx);
        } else {
            self.add_sessions_to_group_for_runtime(target_runtime_id, group_id, session_ids, cx);
        }
    }

    /// Adds one session to a group from the session's own menu.
    pub(in crate::app) fn add_session_to_group_from_menu(
        &mut self,
        group_id: &str,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.add_sessions_to_group_from_menu(
            group_id,
            std::slice::from_ref(&session_id.to_string()),
            cx,
        );
    }

    /// Adds every session of a menu selection to one group.
    pub(in crate::app) fn add_sessions_to_group_from_menu(
        &mut self,
        group_id: &str,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        let Some(workspace_id) = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.workspace_id.clone())
        else {
            return;
        };
        let session_workspaces = self.sidebar_session_workspaces();
        // Moving a member also changes its source group, which may disappear
        // entirely. Capture those ids before the organization removes them.
        let source_memberships = session_ids
            .iter()
            .filter(|id| session_workspaces.get(id.as_str()) == Some(&workspace_id))
            .filter_map(|id| {
                self.ui_state
                    .sidebar
                    .organization
                    .group_of_session(id)
                    .filter(|source| *source != group_id)
                    .map(|source| (source.to_string(), id.clone()))
            })
            .collect::<Vec<_>>();
        if !self.ui_state.sidebar.organization.add_sessions_to_group(
            group_id,
            session_ids,
            &session_workspaces,
        ) {
            return;
        }
        self.ui_state
            .sidebar
            .organization
            .collapsed_group_ids
            .remove(group_id);
        let mut changed_groups = source_memberships
            .into_iter()
            .filter(|(source, session_id)| {
                self.ui_state
                    .sidebar
                    .organization
                    .group(source)
                    .is_none_or(|group| !group.contains(session_id))
            })
            .map(|(source, _)| source)
            .collect::<BTreeSet<_>>();
        changed_groups.insert(group_id.to_string());
        self.sync_user_session_groups(&changed_groups);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        for changed_group_id in changed_groups {
            self.sync_remote_group_membership(&changed_group_id, cx);
        }
        cx.notify();
    }

    /// Removes one session from whatever group holds it.
    pub(in crate::app) fn remove_session_from_group_from_menu(
        &mut self,
        group_id: &str,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self
            .ui_state
            .sidebar
            .organization
            .remove_sessions_from_group(group_id, std::slice::from_ref(&session_id.to_string()))
        {
            return;
        }
        self.release_group_session_views(std::slice::from_ref(&session_id.to_string()));
        self.sync_user_session_group(group_id);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.sync_remote_group_membership(group_id, cx);
        cx.notify();
    }

    /// Removes every session of a menu selection from the group holding it.
    ///
    /// A batch selection can straddle groups, so each session leaves the group
    /// it is actually in instead of the one the right-clicked row happens to be
    /// in.
    pub(in crate::app) fn remove_sessions_from_groups_from_menu(
        &mut self,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        let memberships = session_ids
            .iter()
            .filter_map(|session_id| {
                self.ui_state
                    .sidebar
                    .organization
                    .group_of_session(session_id)
                    .map(|group_id| (group_id.to_string(), session_id.clone()))
            })
            .collect::<Vec<_>>();
        let mut removed = Vec::new();
        let mut changed_groups = BTreeSet::new();
        for (group_id, session_id) in memberships {
            let members = std::slice::from_ref(&session_id);
            if self
                .ui_state
                .sidebar
                .organization
                .remove_sessions_from_group(&group_id, members)
            {
                removed.push(session_id);
                changed_groups.insert(group_id);
            }
        }
        if removed.is_empty() {
            return;
        }
        self.release_group_session_views(&removed);
        self.sync_user_session_groups(&changed_groups);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        for changed_group_id in changed_groups {
            self.sync_remote_group_membership(&changed_group_id, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_sidebar_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let Some(collapsed) = self
            .ui_state
            .sidebar
            .organization
            .toggle_group_collapsed(group_id)
        else {
            return;
        };
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupCollapsed {
                group_id: group_id.to_string(),
                collapsed,
            },
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn begin_sidebar_group_rename(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .ui_state
            .sidebar
            .organization
            .group(&group_id)
            .map(|group| group.name.clone())
        else {
            return;
        };
        self.retain_sidebar_hover_preview();
        self.sidebar_rename_runtime_id = Some(self.active_sidebar_runtime_id());
        self.sidebar_rename_target = Some(SidebarRenameTarget::Group(group_id));
        self.sidebar_rename_error = None;
        self.sidebar_rename_input.update(cx, |input, cx| {
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(in crate::app) fn toggle_session_group_pin(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let pinned = !self.ui_state.sidebar.organization.group_is_pinned(group_id);
        if !self
            .ui_state
            .sidebar
            .organization
            .set_group_pinned(group_id, pinned)
        {
            return;
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupPinned {
                group_id: group_id.to_string(),
                pinned,
            },
            cx,
        );
        cx.notify();
    }

    /// Applies a group-level auto continue to every member.
    ///
    /// The runtime loop reads the per-session override, so the group flag fans
    /// out into it; the group flag itself is what the menu renders.
    pub(in crate::app) fn set_session_group_auto_continue(
        &mut self,
        group_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(members) = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return;
        };
        if !self
            .ui_state
            .sidebar
            .organization
            .set_group_auto_continue(group_id, Some(enabled))
        {
            return;
        }
        for session_id in members {
            let Ok(session_id) = VibexSessionId::parse(&session_id) else {
                continue;
            };
            self.set_auto_continue_enabled(session_id, enabled, cx);
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::SetGroupAutoContinue {
                group_id: group_id.to_string(),
                enabled,
            },
            cx,
        );
        cx.notify();
    }

    /// Dissolves a group. The member sessions stay authoritative and simply
    /// become ungrouped again.
    pub(in crate::app) fn dissolve_session_group(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let members = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
            .unwrap_or_default();
        if !self.ui_state.sidebar.organization.delete_group(group_id) {
            return;
        }
        self.remove_user_session_group(group_id);
        self.release_group_session_views(&members);
        self.clear_sidebar_context_menu_target(cx);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        self.enqueue_remote_sidebar_mutation(
            vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup {
                group_id: group_id.to_string(),
            },
            cx,
        );
        cx.notify();
    }

    /// Deletes a group together with every session it holds.
    ///
    /// Session deletion is irreversible, so the dialog names the count rather
    /// than offering an undo the runtime cannot honour.
    pub(in crate::app) fn confirm_delete_session_group(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(members) = self
            .ui_state
            .sidebar
            .organization
            .group(&group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return;
        };
        if members.is_empty() {
            self.dissolve_session_group(&group_id, cx);
            return;
        }
        let locale = self.resolved_locale();
        let strings = self.strings();
        let entity = cx.weak_entity();
        let count = members.len();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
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
                    let _ = entity.update(cx, |this, cx| this.delete_session_group(&group_id, cx));
                    true
                })
        });
    }

    pub(in crate::app) fn delete_session_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let Some(members) = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .map(|group| group.member_session_ids.clone())
        else {
            return;
        };
        // The group row goes with its sessions, so the user never sees a group
        // pointing at rows that are already being deleted.
        if self.ui_state.sidebar.organization.delete_group(group_id) {
            self.remove_user_session_group(group_id);
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup {
                    group_id: group_id.to_string(),
                },
                cx,
            );
        }
        self.clear_sidebar_context_menu_target(cx);
        let session_ids = members
            .into_iter()
            .filter_map(|session_id| VibexSessionId::parse(&session_id).ok())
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

    pub(in crate::app) fn move_project_order_relative(
        &mut self,
        moving_ids: &[String],
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let groups = self.sidebar_workspace_groups("");
        let ids = groups
            .iter()
            .map(|group| group.project.id.as_str().to_string())
            .collect::<Vec<_>>();
        complete_string_order(&mut self.ui_state.sidebar.project_order, ids);
        let changed = move_strings_relative(
            &mut self.ui_state.sidebar.project_order,
            moving_ids,
            target_id,
            after,
        );
        if changed {
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                    items: moving_ids
                        .iter()
                        .map(|id| vibex_core::RemoteSidebarItemRef {
                            kind: vibex_core::RemoteSidebarItemKind::Project,
                            id: id.clone(),
                        })
                        .collect(),
                    anchor: Some(vibex_core::RemoteSidebarItemRef {
                        kind: vibex_core::RemoteSidebarItemKind::Project,
                        id: target_id.to_string(),
                    }),
                    position: if after {
                        vibex_core::RemoteSidebarDropPosition::After
                    } else {
                        vibex_core::RemoteSidebarDropPosition::Before
                    },
                    project_id: None,
                },
                cx,
            );
        }
        self.invalidate_sidebar_projection_cache();
        cx.notify();
    }

    pub(in crate::app) fn move_session_order_relative(
        &mut self,
        moving_ids: &[String],
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        // Re-snapshot the manual band to the order the user currently sees
        // before applying the move. Appending missing sessions to the tail of
        // a stale band instead would demote the visible top cluster (often
        // the running sessions) to the bottom of the sidebar.
        let original_order = self.sidebar_state.row_order.clone();
        self.sidebar_state.row_order = self
            .ordered_sidebar_session_projects()
            .into_iter()
            .map(|(session_id, _)| session_id)
            .collect::<Vec<_>>();
        let changed = move_strings_relative(
            &mut self.sidebar_state.row_order,
            moving_ids,
            target_id,
            after,
        ) || self.sidebar_state.row_order != original_order;
        if changed {
            self.ui_state.sidebar.session_order_anchored_at_ms = unix_timestamp_ms();
            // The drag targets the rows the reader sees. Keeping a field sort
            // would ignore the drop, so the new arrangement is manual.
            self.ui_state.sidebar.session_sort = SidebarSessionSort::Manual;
            self.queue_agent_ui_state();
            self.publish_sidebar_invalidation();
            self.enqueue_remote_sidebar_mutation(
                vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                    items: moving_ids
                        .iter()
                        .map(|id| vibex_core::RemoteSidebarItemRef {
                            kind: vibex_core::RemoteSidebarItemKind::Session,
                            id: id.clone(),
                        })
                        .collect(),
                    anchor: Some(vibex_core::RemoteSidebarItemRef {
                        kind: vibex_core::RemoteSidebarItemKind::Session,
                        id: target_id.to_string(),
                    }),
                    position: if after {
                        vibex_core::RemoteSidebarDropPosition::After
                    } else {
                        vibex_core::RemoteSidebarDropPosition::Before
                    },
                    project_id: None,
                },
                cx,
            );
        }
        self.invalidate_sidebar_projection_cache();
        cx.notify();
    }

    pub(in crate::app) fn move_new_session_agent_order_relative(
        &mut self,
        moving_id: &str,
        target_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) {
        let entries = self
            .agent_snapshots
            .iter()
            .filter(|agent| is_new_session_agent_offered(agent))
            .map(|agent| AgentOrderEntry {
                id: agent.id.as_str().to_string(),
                label: agent.label.clone(),
            })
            .collect::<Vec<_>>();
        // Complete against the order the user currently sees so a single drag
        // keeps the relative position of every other agent.
        let visible_ids = ordered_agent_ids(&entries, &self.agent_ordering());
        complete_string_order(&mut self.ui_state.agent_tab_order, visible_ids);
        if move_string_relative(
            &mut self.ui_state.agent_tab_order,
            moving_id,
            target_id,
            after,
        ) {
            self.queue_ui_state();
        }
        self.sync_management_agent_ordering(cx);
        cx.notify();
    }

    /// Ordering inputs shared by the new-session Agent selector and the
    /// Management Center Agent sidebar.
    pub(in crate::app) fn agent_ordering(&self) -> AgentOrdering {
        AgentOrdering::new(
            self.ui_state.agent_sort_strategy,
            self.ui_state.agent_tab_order.clone(),
        )
        .with_usage_counts(self.agent_usage_counts())
    }

    /// Enabled Agents in the shared ordering, consumed by the provider/model
    /// Agent row.
    ///
    /// The row switches a live session's runtime, so an Agent that cannot carry
    /// a session yet is not one of its choices.
    pub(in crate::app) fn runtime_agent_choices(&self) -> Vec<AgentSnapshotEntry> {
        ordered_runtime_agent_choices(&self.agent_snapshots, &self.agent_ordering())
    }

    /// The new-session home's Agent chips: the row's Agents plus the ones whose
    /// download is still running.
    pub(in crate::app) fn new_session_agent_choices(&self) -> Vec<AgentSnapshotEntry> {
        ordered_new_session_agent_choices(&self.agent_snapshots, &self.agent_ordering())
    }

    pub(in crate::app) fn agent_usage_counts(&self) -> BTreeMap<String, u64> {
        let mut counts = BTreeMap::new();
        if self.sessions.is_empty() && !self.sessions_loaded {
            if let Some(mirror) = self
                .sidebar_mirrors
                .get(self.runtime_registry.active_runtime_id())
            {
                for session in &mirror.sessions {
                    if session.deleted_at_ms.is_some() {
                        continue;
                    }
                    *counts.entry(session.agent_id.clone()).or_insert(0) += 1;
                }
            }
            return counts;
        }
        for session in &self.sessions {
            if session.deleted_at_ms.is_some() {
                continue;
            }
            *counts
                .entry(session.agent_id.as_str().to_string())
                .or_insert(0) += 1;
        }
        counts
    }

    pub(in crate::app) fn set_agent_sort_strategy(
        &mut self,
        strategy: AgentSortStrategy,
        cx: &mut Context<Self>,
    ) {
        self.ui_state.agent_sort_strategy = strategy;
        self.ui_state.agent_tab_order.clear();
        self.new_session_agent_tabs_revealed = None;
        self.queue_ui_state();
        self.sync_management_agent_ordering(cx);
        cx.notify();
    }

    pub(in crate::app) fn sync_management_agent_ordering(&mut self, cx: &mut Context<Self>) {
        let ordering = self.agent_ordering();
        self.management_view.update(cx, |management, cx| {
            management.set_agent_ordering(ordering, cx)
        });
    }

    /// Makes `session_id`'s view the borrowed one.
    ///
    /// Every session that is on screen owns a persistent entry in
    /// [`Self::session_views`]. Borrowing moves that entry into `self.view` and
    /// puts the previously borrowed entry back where it came from, so a view is
    /// never copied, merged or dropped by a switch: it is the same allocation
    /// before and after. That is what makes several panes independent — the
    /// state of a pane that is not being rendered simply stays in the store.
    ///
    /// Returns whether the session already had a view. A `false` answer means
    /// the caller is looking at a fresh, still-empty view and should load one.
    pub(in crate::app) fn borrow_session_view(&mut self, session_id: &VibexSessionId) -> bool {
        self.borrow_session_view_weighed(session_id, true)
    }

    /// Borrows a view for work that runs outside the render pass, cheaply.
    ///
    /// Layout and prepaint run after the render pass handed every pane's view
    /// back, so a pane that renders a row there has to borrow its own view
    /// again. That swap happens many times per frame, and re-weighing either
    /// side of it would walk a whole timeline each time for a number the render
    /// pass refreshes anyway. The entry keeps the footprint it was last stored
    /// with; only the map move and the LRU touch are paid here.
    pub(in crate::app) fn borrow_session_view_unweighed(
        &mut self,
        session_id: &VibexSessionId,
    ) -> bool {
        self.borrow_session_view_weighed(session_id, false)
    }

    pub(in crate::app) fn borrow_session_view_weighed(
        &mut self,
        session_id: &VibexSessionId,
        weigh: bool,
    ) -> bool {
        if self.view_session_id.as_ref() == Some(session_id) {
            return self.timeline.session_id.as_ref() == Some(session_id);
        }
        let key = session_id.as_str().to_string();
        let previous_key = self.view_session_id.take();
        let previous = std::mem::replace(
            &mut self.view,
            SessionView::new(self.ui_state.session.content_width),
        );
        if let Some(previous_key) = previous_key {
            let previous_key = previous_key.as_str().to_string();
            if weigh {
                self.store_session_view(previous_key, previous);
            } else {
                self.insert_session_view(previous_key, previous);
            }
        }
        self.view_session_id = Some(session_id.clone());
        match self.session_views.remove(&key) {
            Some(entry) => {
                self.session_view_lru.retain(|cached| cached != &key);
                self.view = entry;
                self.timeline.session_id.as_ref() == Some(session_id)
            }
            None => false,
        }
    }

    /// The session whose view is currently borrowed.
    ///
    /// The composer renders for the borrowed view, so a group pane composes for
    /// its own session while the sidebar keeps its selection.
    pub(in crate::app) fn view_session(&self) -> Option<&AgentSession> {
        let session_id = self.view_session_id.as_ref()?;
        self.registered_session(session_id.as_str())
    }

    /// Borrows `session_id`'s view for an input event.
    ///
    /// Returns whether the borrowed view changed, so the caller can hand it
    /// back. A keystroke must be handled against the session that owns the
    /// textarea, not against whichever session the sidebar happens to show.
    pub(in crate::app) fn focus_view_for_input(&mut self, session_id: &VibexSessionId) -> bool {
        if self.view_session_id.as_ref() == Some(session_id) {
            return false;
        }
        let _ = self.borrow_session_view(session_id);
        true
    }

    /// The Agent a session's row should show, from that session's own view.
    ///
    /// A view that is borrowed for rendering is not in the store, so reading
    /// only the store made the row of a pane that lost focus fall back to the
    /// session's original Agent and drop the one the user had picked.
    pub(in crate::app) fn session_desired_agent_id(&self, session_id: &str) -> Option<&AgentId> {
        if self.view_session_id.as_ref().map(VibexSessionId::as_str) == Some(session_id) {
            return self
                .runtime_selection
                .as_ref()
                .map(|state| &state.desired.agent_id);
        }
        self.session_views
            .get(session_id)
            .and_then(|view| view.runtime_selection.as_ref())
            .map(|state| &state.desired.agent_id)
    }

    /// The borrowed view's composer textarea, if it has one yet.
    pub(in crate::app) fn composer_input_entity(&self) -> Option<Entity<TextareaState>> {
        self.composer_input.clone()
    }

    /// The borrowed view's composer textarea, created and wired on first use.
    ///
    /// Every session owns its own textarea, so a pane's draft, cursor and IME
    /// state belong to that session alone. That is what lets a pane render the
    /// same composer as the main workbench without typing into it. The textarea
    /// is built empty and then filled from the session's stored draft: the view
    /// may be brand new because the cache evicted the one that held the text.
    pub(in crate::app) fn ensure_composer_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        if let Some(input) = self.composer_input.clone() {
            if self.composer_subscription.is_none() {
                let session_id = self.view_session_id.clone();
                self.composer_subscription =
                    Some(subscribe_composer_input(&input, session_id, window, cx));
            }
            return input;
        }
        let placeholder = self.strings().message_agent;
        // One row, for the reason given where the first composer input is built.
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        let session_id = self.view_session_id.clone();
        self.composer_subscription = Some(subscribe_composer_input(&input, session_id, window, cx));
        self.composer_input = Some(input.clone());
        self.composer_applied_placeholder = SharedString::from(placeholder);
        if let Some(session_id) = self.view_session_id.clone() {
            self.restore_composer_draft(&session_id, &input, window, cx);
        }
        input
    }

    /// Saves the borrowed view's unsent Composer content under its session.
    ///
    /// Called from every edit that can change the draft, so the store is already
    /// current when the session is left: a switch never has to read a textarea
    /// whose view is about to be parked or evicted.
    pub(in crate::app) fn remember_composer_draft(&mut self, cx: &App) {
        let Some(session_id) = self.view_session_id.clone() else {
            return;
        };
        let Some(input) = self.composer_input.clone() else {
            return;
        };
        let draft = ComposerDraft {
            content: input.read(cx).content(),
            attachments: self.composer_attachments.clone(),
            command_entry: self.composer_command_entry.clone(),
            attachment_serial: self.composer_attachment_serial,
            schedule: self.composer_message_schedule(),
        };
        self.composer_drafts.save(session_id.as_str(), draft);
        if self.composer_queue_edit_in_composer.is_none() {
            self.sync_composer_draft_to_runtime(session_id.as_str(), cx);
        }
    }

    /// Fills a freshly built textarea with the session's stored draft.
    ///
    /// Text, atomic reference tokens, attachments, the selected command entry
    /// and the marker serial come back together, so a restored draft behaves
    /// exactly like the one that was typed. `set_value` suppresses its own
    /// change event, which is why the view fields are written here rather than
    /// left to the composer's edit path.
    pub(in crate::app) fn restore_composer_draft(
        &mut self,
        session_id: &VibexSessionId,
        input: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.composer_drafts.get(session_id.as_str()).cloned() else {
            return;
        };
        self.composer_attachment_serial =
            self.composer_attachment_serial.max(draft.attachment_serial);
        self.composer_attachments = draft.attachments;
        self.composer_command_entry = draft.command_entry;
        input.update(cx, |input, cx| {
            input.set_value(draft.content, window, cx);
            // `set_value` resets a multi-line caret to the start; a restored
            // draft keeps writing where the reader left off.
            let end = input.value().len();
            input.set_selected_range(end..end, cx);
        });
    }

    /// Whether `session_id` already owns a view, borrowed or stored.
    pub(in crate::app) fn session_view_exists(&self, session_id: &VibexSessionId) -> bool {
        self.view_session_id.as_ref() == Some(session_id)
            || self.session_views.contains_key(session_id.as_str())
    }

    /// The authoritative end sequence of a session's view, whichever view is
    /// currently borrowed.
    pub(in crate::app) fn session_view_end_sequence(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<i64> {
        if self.view_session_id.as_ref() == Some(session_id) {
            return self.timeline.authoritative_end_sequence;
        }
        self.session_views
            .get(session_id.as_str())
            .and_then(|view| view.timeline.authoritative_end_sequence)
    }

    /// Makes sure `session_id` has a view, without caring whether it is the one
    /// currently borrowed.
    ///
    /// A group pane calls this before it renders: the pane owns its session's
    /// view for the whole time the session is a member, whether or not the
    /// session is the one the sidebar selected.
    pub(in crate::app) fn ensure_session_view(&mut self, session_id: &VibexSessionId) -> bool {
        if self.view_session_id.as_ref() == Some(session_id) {
            return true;
        }
        // Look the key up borrowed: this runs for every group member on every
        // frame, and only a view that is actually missing needs an owned key.
        if self.session_views.contains_key(session_id.as_str()) {
            return true;
        }
        self.store_session_view(
            session_id.as_str().to_string(),
            SessionView::new(self.ui_state.session.content_width),
        );
        false
    }

    /// Stores a view under its session id, bounded by the shared view budget.
    ///
    /// Group members are pinned, so a pane never loses the conversation it is
    /// showing to an unrelated session's memory pressure.
    pub(in crate::app) fn store_session_view(&mut self, key: String, mut entry: SessionView) {
        // Refresh this entry's footprint once, on the way in. Everything already
        // in the store is frozen (a cached view is not mutated), so the eviction
        // pass can sum these numbers instead of re-walking every stored view's
        // timeline on every borrow/release — which a split paid twice per pane,
        // per frame.
        entry.resident_bytes = entry
            .calculate_estimated_resident_bytes()
            .saturating_mul(AGENT_SESSION_VIEW_ALLOCATION_OVERHEAD)
            / 2;
        let stored_bytes = self
            .session_views
            .values()
            .map(|view| view.resident_bytes)
            .fold(0_usize, usize::saturating_add);
        // Building the pinned set walks every grouped session. It is only read
        // when the store actually has to evict, so a store that cannot evict
        // must not pay for it.
        let may_evict = self.session_views.len() >= AGENT_SESSION_VIEW_CACHE_LIMIT
            || stored_bytes.saturating_add(entry.resident_bytes) > AGENT_SESSION_VIEW_CACHE_BYTES;
        let pinned = if may_evict {
            self.pinned_session_view_ids()
        } else {
            BTreeSet::new()
        };
        let evicted = insert_bounded_session_view_with_pins(
            &mut self.session_views,
            &mut self.session_view_lru,
            key,
            entry,
            SessionViewBudget {
                limit: AGENT_SESSION_VIEW_CACHE_LIMIT,
                max_bytes: AGENT_SESSION_VIEW_CACHE_BYTES,
            },
            |entry| entry.resident_bytes,
            &pinned,
        );
        self.retire_evicted_session_views(evicted);
        if may_evict {
            self.pending_composer_geometries.retain(|session_id, _| {
                self.session_views.contains_key(session_id)
                    || self
                        .view_session_id
                        .as_ref()
                        .is_some_and(|borrowed| borrowed.as_str() == session_id)
            });
        }
    }

    /// Puts a view back into the store under its session id, keeping the
    /// footprint it was last weighed at.
    ///
    /// The transient borrows layout and prepaint make to render a pane against
    /// its own view come through here, and they run once per rendered row, so
    /// this path must not re-walk a timeline, sum every stored footprint or
    /// build the pinned set. The budget stays enforced by
    /// [`Self::store_session_view`], which is what the render pass hands every
    /// pane's view back through.
    pub(in crate::app) fn insert_session_view(&mut self, key: String, mut entry: SessionView) {
        if let Some(mut previous) = self.session_views.remove(&key) {
            self.release_session_view_image_resources(&mut previous, None);
        }
        self.session_view_lru.retain(|cached| cached != &key);
        if AGENT_SESSION_VIEW_CACHE_LIMIT == 0
            || entry.resident_bytes > AGENT_SESSION_VIEW_CACHE_BYTES
        {
            self.release_session_view_image_resources(&mut entry, None);
            self.pending_composer_geometries.remove(&key);
            return;
        }
        self.session_views.insert(key.clone(), entry);
        touch_session_view_lru(&mut self.session_view_lru, &key);
    }

    /// Sessions whose view must survive eviction: the selected session and
    /// every session a group workspace is currently painting.
    ///
    /// A painted pane owns its view whether or not it holds the keyboard, so
    /// the set comes from the painted panes rather than from the presentation
    /// budget: evicting the view of a pane that just lost focus would blank the
    /// conversation the reader is still looking at.
    pub(in crate::app) fn pinned_session_view_ids(&self) -> BTreeSet<String> {
        let mut pinned = BTreeSet::new();
        if let Some(selected) = self.selected_session_id.as_ref() {
            pinned.insert(selected.as_str().to_string());
        }
        if let Some(live) = self.view_session_id.as_ref() {
            pinned.insert(live.as_str().to_string());
        }
        if self.bot_shell.bot_mode
            && let Some(bot_wiring::BotSpaceTarget::Bot(bot_id)) =
                self.bot_shell.space_target.as_ref()
            && let Some(active_sid) = self.bot_shell.active_session_id_for_bot(bot_id)
        {
            pinned.insert(active_sid.as_str().to_string());
        }
        if let Some(layout) = self
            .active_pane_host()
            .and_then(|host| self.pane_layout(&host))
        {
            pinned.extend(layout.painted_session_ids());
        }
        pinned.extend(self.pinned_side_chat_session_ids());
        pinned.extend(self.session_popouts.pinned_session_ids(&self.bot_shell));
        pinned
    }

    /// Drops a session's stored view. The borrowed view is left alone; callers
    /// that need it gone borrow another session first.
    pub(in crate::app) fn forget_session_view(&mut self, session_id: &str) {
        if let Some(mut view) = self.session_views.remove(session_id) {
            self.release_session_view_image_resources(&mut view, None);
        }
        self.session_view_lru.retain(|cached| cached != session_id);
        self.pending_composer_geometries.remove(session_id);
        self.composer_views.remove(session_id);
        self.timeline_surface_views.remove(session_id);
        self.turn_preview_rail_views.remove(session_id);
        self.secondary_session_companions.remove(session_id);
    }

    pub(in crate::app) fn clipboard_attachment_bucket(&self) -> Option<PathBuf> {
        self.config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"))
    }

    pub(in crate::app) fn retire_render_images(
        &mut self,
        images: impl IntoIterator<Item = Arc<RenderImage>>,
    ) {
        self.preview_texture_graveyard.extend(images);
    }

    pub(in crate::app) fn retire_render_images_with_cx(
        &mut self,
        images: impl IntoIterator<Item = Arc<RenderImage>>,
        cx: &mut App,
    ) {
        for image in std::mem::take(&mut self.preview_texture_graveyard) {
            cx.drop_image(image, None);
        }
        for image in images {
            cx.drop_image(image, None);
        }
    }

    pub(in crate::app) fn retire_evicted_session_views(&mut self, evicted: Vec<SessionView>) {
        for mut view in evicted {
            self.release_session_view_image_resources(&mut view, None);
        }
    }

    /// Release thumbnail and preview GPU textures held by a parked or evicted
    /// `SessionView` into the workbench graveyard so the next frame drops them
    /// from the sprite atlas and frees their CPU pixel buffers.
    pub(in crate::app) fn release_session_view_image_resources(
        &mut self,
        view: &mut SessionView,
        cx: Option<&mut App>,
    ) {
        let retired_thumbnails = view.user_message_thumbnail_cache.clear();
        let had_thumbnails = !retired_thumbnails.is_empty();
        self.retire_render_images(retired_thumbnails);
        if had_thumbnails {
            // Cached turn views retain painted `RenderImage` references inside
            // GPUI's retained element tree; dropping them guarantees no strong
            // ref outlives the thumbnail cache clear.
            view.timeline_turn_views.clear();
        }
        if let Some(mut preview) = view.attachment_image_preview.take() {
            self.retire_render_images(preview.take_pending_textures());
            if let Some(rendered) = preview.rendered.take() {
                self.preview_texture_graveyard.push(rendered.render);
            }
            if let Some(cx) = cx {
                gpui::ImageSource::Resource(gpui::Resource::Path(preview.image_source))
                    .remove_asset(cx);
            }
        }
        if had_thumbnails {
            view.resident_bytes = view
                .calculate_estimated_resident_bytes()
                .saturating_mul(AGENT_SESSION_VIEW_ALLOCATION_OVERHEAD)
                / 2;
        }
    }

    /// Release cached thumbnail textures and preview assets for every parked
    /// session view that is no longer visibly pinned on screen.
    pub(in crate::app) fn release_inactive_session_view_image_resources(&mut self, cx: &mut App) {
        let pinned = self.pinned_session_view_ids();
        let inactive_keys: Vec<String> = self
            .session_views
            .keys()
            .filter(|key| !pinned.contains(key.as_str()))
            .cloned()
            .collect();
        for key in inactive_keys {
            if let Some(mut view) = self.session_views.remove(&key) {
                self.release_session_view_image_resources(&mut view, Some(cx));
                self.session_views.insert(key, view);
            }
        }
        self.retire_render_images_with_cx(std::iter::empty(), cx);
    }

    /// Parks a Composer measurement for the session it was taken for.
    ///
    /// Called from a prepaint hook, which cannot write into the pane's own view:
    /// see [`Self::pending_composer_geometries`]. Returns whether the value
    /// moved, so the caller only asks for a repaint when there is something new
    /// to paint.
    pub(in crate::app) fn record_composer_geometry(
        &mut self,
        session_id: Option<&str>,
        update: impl FnOnce(&mut ComposerGeometry),
    ) -> bool {
        let Some(session_id) = session_id else {
            // No session to route by means the borrowed view is the only
            // candidate left.
            let before = self.composer_geometry;
            update(&mut self.composer_geometry);
            return self.composer_geometry != before;
        };
        let entry = self
            .pending_composer_geometries
            .entry(session_id.to_string())
            .or_default();
        let before = *entry;
        update(entry);
        *entry != before
    }

    /// Adopts the bounds this pane's own prepaint measured last frame.
    ///
    /// The composer reads its geometry while it renders — the command menu and
    /// the runtime cascade anchor to it — so the parked measurement is folded
    /// into the borrowed view here, once per pane per frame.
    pub(in crate::app) fn adopt_composer_geometry(&mut self) {
        let Some(session_id) = self
            .view_session_id
            .as_ref()
            .map(|id| id.as_str().to_string())
        else {
            return;
        };
        // Keep the entry: the prepaint hook compares the next measurement
        // against it, so consuming it here made every frame look changed and
        // notified the workbench from prepaint forever.
        if let Some(geometry) = self.pending_composer_geometries.get(&session_id).copied() {
            self.composer_geometry = geometry;
        }
    }

    /// Borrows `session_id`'s view, runs `body`, and hands the view back.
    ///
    /// This is the only way render code may touch another session's view. The
    /// closure receives `&mut Self` with the target view borrowed, so it can use
    /// the ordinary `self.timeline` / `self.conversation_turns_cache` accesses.
    pub(in crate::app) fn with_session_view<R>(
        &mut self,
        session_id: &VibexSessionId,
        body: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let had_view = self.borrow_session_view(session_id);
        if !had_view && self.timeline.session_id.is_none() {
            // A view with no timeline yet still has to be the borrowed one while
            // the body runs, so a pane can render its loading state.
            self.timeline.session_id = Some(session_id.clone());
        }
        let outcome = body(self);
        self.release_session_view();
        outcome
    }

    /// Borrows `session_id`'s view for work that runs after the render pass.
    ///
    /// A session group builds its panes during the render pass but lays them
    /// out and paints them afterwards, when the borrowed view already belongs
    /// to the focused pane. Every row a pane paints there — its payloads, its
    /// expansion state, its measured heights — would otherwise be resolved
    /// against the focused session's view, which froze a working pane's
    /// timeline and left blank bands in it. The same holds for an input event
    /// that reaches a pane the keyboard does not: a wheel event clears the
    /// follow state of the pane under the pointer, not of the focused one.
    ///
    /// This borrow makes the pane's own view current for the duration of
    /// `body`, and hands the primary back afterwards so the invariant
    /// [`Self::release_session_view`] protects still holds for whatever runs
    /// next.
    ///
    /// A view that is missing is deliberately left without a session id: naming
    /// its session there would mark it loaded, and the pane loader skips a view
    /// whose timeline is already named, so it would never fetch one.
    ///
    /// The swap is unweighed: it happens once per rendered row, and the render
    /// pass already weighs a view when it hands it back.
    pub(in crate::app) fn with_session_view_for_render<R>(
        &mut self,
        session_id: Option<&VibexSessionId>,
        body: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let Some(session_id) = session_id else {
            // No session to route by means the borrowed view is the only
            // candidate left.
            return body(self);
        };
        let _ = self.borrow_session_view_unweighed(session_id);
        let outcome = body(self);
        self.release_session_view_unweighed();
        outcome
    }

    /// Hands the borrowed view back to the store and re-borrows the session the
    /// primary workbench renders.
    ///
    /// The primary workbench must always find the selected session's view
    /// borrowed, because every non-pane code path reads `self.timeline` as "the
    /// selected session's timeline".
    pub(in crate::app) fn release_session_view(&mut self) {
        self.release_session_view_weighed(true)
    }

    /// Hands back a view borrowed for layout or prepaint, without re-weighing
    /// either side of the swap.
    pub(in crate::app) fn release_session_view_unweighed(&mut self) {
        self.release_session_view_weighed(false)
    }

    pub(in crate::app) fn release_session_view_weighed(&mut self, weigh: bool) {
        let primary = self.selected_session_id.clone();
        match primary {
            Some(primary) => {
                if weigh {
                    let _ = self.borrow_session_view(&primary);
                } else {
                    let _ = self.borrow_session_view_unweighed(&primary);
                }
            }
            None => {
                if let Some(previous_key) = self.view_session_id.take() {
                    let previous = std::mem::replace(
                        &mut self.view,
                        SessionView::new(self.ui_state.session.content_width),
                    );
                    let previous_key = previous_key.as_str().to_string();
                    if weigh {
                        self.store_session_view(previous_key, previous);
                    } else {
                        self.insert_session_view(previous_key, previous);
                    }
                }
            }
        }
    }

    /// Applies a newly loaded authoritative timeline to a session's view,
    /// whether or not that view is the borrowed one.
    pub(in crate::app) fn adopt_session_view_timeline(
        &mut self,
        session_id: VibexSessionId,
        items: Vec<vibex_core::TimelineItem>,
    ) {
        let _ = self.ensure_session_view(&session_id);
        self.with_session_view(&session_id, |this| {
            let content_changed = this.timeline.session_id.as_ref() != Some(&session_id)
                || this.timeline.items != items;
            if content_changed {
                this.view.invalidate_render_caches();
            }
            reset_pending_user_requests(&mut this.pending_user_request_ids, &session_id, &items);
            this.timeline
                .replace_authoritative(session_id.clone(), items);
            // The pane load reads the whole conversation, so its leading end is
            // the session's first row rather than a turn boundary it had to look
            // for.
            this.timeline_has_older = false;
            this.timeline_starts_mid_turn = false;
            this.timeline_live_gap_sequence = None;
            this.agent_loading = false;
            this.reconcile_optimistic_user_message();
            this.reconcile_pending_user_message_edit();
            this.rebuild_timeline_sizes();
        });
    }

    /// Re-derives the geometry of the borrowed view after it changed shape.
    ///
    /// A view that was measured against another width (or another content width
    /// setting) has to re-estimate its rows, otherwise a pane that just joined a
    /// split would paint the previous layout's row heights.
    pub(in crate::app) fn refresh_borrowed_view_geometry(&mut self) {
        // Only the content-width *setting* can be judged here, and it is judged
        // against the value this view was last laid out with. A change to the
        // pane's own width is a reflow rather than an invalidation, and it is
        // handled where the width is actually known: prepaint reports it through
        // [`Self::sync_session_view_layout_width`], which retargets the table and
        // keeps the measurements as its seed.
        let content_width_changed = self.view.content_width != self.ui_state.session.content_width;
        self.view.content_width = self.ui_state.session.content_width;
        let turns_cache_changed = self.conversation_turns_cache_key.as_ref()
            != Some(&self.current_conversation_turns_cache_key());
        let geometry_changed = content_width_changed;
        if geometry_changed {
            // A new content-width cap re-wraps every body, so the memoized
            // estimates describe the old box. The measured heights stay as the
            // seed the next prepaint corrects — the same rule a pane resize
            // follows — because an estimate in the row table for even one
            // frame moves the restored view's scroll offset.
            self.retarget_timeline_layout_width();
        }
        if geometry_changed || turns_cache_changed {
            self.rebuild_timeline_sizes();
        }
        // A view parked while its session kept working comes back with a
        // projection its row table no longer describes: nothing measured the
        // parked view while the replacement landed. Re-derive the table against
        // the current projection, but keep the measured heights as its seed:
        // `rebuild_timeline_sizes` retains the turns the projection still holds
        // and estimates only the ones it does not, and the next prepaint
        // corrects whatever the replacement changed. Dropping every measurement
        // here routed the whole restored view through character-count estimates
        // for a frame — a visible bounce on the bottom edge, where the scroll
        // offset is resolved from the table itself.
        if self.timeline.revision != self.timeline_row_sizes_revision {
            self.rebuild_timeline_sizes();
        }
        // Retain the last painted geometry while the live document catches up.
        // Releasing the shrink guard allows its next real measurement to settle
        // without routing the restored view through character-count estimates.
        self.timeline_measured_turn_layout_signatures.clear();
        self.timeline_settled_turn_measured_fingerprints.clear();
        self.timeline_turn_views.clear();
        self.timeline_streaming_shrink_candidates.clear();
        // A reader who was not following the bottom gets the anchored row back
        // under the viewport once the render has rebuilt the row table.
        self.timeline_scroll_anchor_pending =
            !self.timeline_follow.following_bottom && self.timeline_follow.has_anchor();
    }

    pub(in crate::app) fn refresh_agent_token_usage(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_selected = self.selected_session_id.as_ref() == Some(session_id);
        let is_mounted = is_selected || self.session_view_exists(session_id);
        if !is_mounted {
            return false;
        }
        let Some(runtime) = self.local_authority() else {
            // A paired runtime serves the same snapshot over Remote v2. The
            // read is asynchronous, so the indicator updates when it lands
            // instead of reporting an immediate change.
            if is_selected {
                self.request_remote_token_usage(session_id.clone(), cx);
            }
            return false;
        };
        // Every streamed chunk publishes an attachment update, and a cold
        // binding resolves the snapshot by opening and migrating the database.
        // The read therefore runs on the background executor — the UI thread
        // only sees the finished value — and a session only ever has one read
        // in flight, with a dirty bit ensuring the latest update is never lost.
        let tracked_session_id = session_id.clone();
        if !self
            .token_usage_reads_in_flight
            .insert(tracked_session_id.clone())
        {
            self.token_usage_reads_dirty.insert(tracked_session_id);
            return false;
        }
        self.token_usage_reads_dirty.remove(&tracked_session_id);
        let request_session_id = tracked_session_id.clone();
        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let usage = cx
                    .background_spawn(async move {
                        runtime_token_usage_snapshot(&runtime, &request_session_id)
                            .ok()
                            .flatten()
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.token_usage_reads_in_flight.remove(&tracked_session_id);
                    let dirty = this.token_usage_reads_dirty.remove(&tracked_session_id);
                    let changed = if this.selected_session_id.as_ref() == Some(&tracked_session_id)
                    {
                        if this.token_usage == usage {
                            false
                        } else {
                            this.token_usage = usage;
                            true
                        }
                    } else if this.session_view_exists(&tracked_session_id) {
                        this.with_session_view(&tracked_session_id, |this| {
                            if this.token_usage == usage {
                                false
                            } else {
                                this.token_usage = usage;
                                true
                            }
                        })
                    } else {
                        false
                    };
                    if changed {
                        this.notify_composer_view(Some(&tracked_session_id), cx);
                        cx.notify();
                    }
                    if dirty {
                        this.refresh_agent_token_usage(&tracked_session_id, cx);
                    }
                });
            },
        )
        .detach();
        false
    }

    /// Reads the live token snapshot from the paired runtime. Only one request
    /// per session is in flight so a burst of runtime events cannot queue
    /// duplicate RPCs.
    ///
    /// Runtime events arrive for every ACP message while the session streams,
    /// so reads are also spaced: at most one per
    /// [`remote_read_pacing::REMOTE_TOKEN_USAGE_MIN_INTERVAL`], with one
    /// trailing read for a request that landed inside the window or behind the
    /// read in flight — the last update of a turn still reaches the indicator.
    pub(in crate::app) fn request_remote_token_usage(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let now = cx.background_executor().now();
        let wait = self.remote_reads.token_usage_wait(&session_id, now);
        if self.remote_token_usage_in_flight.as_ref() == Some(&session_id) || !wait.is_zero() {
            self.schedule_trailing_remote_token_usage(session_id, wait, cx);
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.remote_reads.token_usage_trailing_task = None;
        self.remote_reads.token_usage_last_read = Some((session_id.clone(), now));
        self.remote_token_usage_in_flight = Some(session_id.clone());
        let request_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .session_token_usage(request_session_id)
                .await
        });
        self.remote_token_usage_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.remote_token_usage_task = None;
                if this.remote_token_usage_in_flight.as_ref() == Some(&session_id) {
                    this.remote_token_usage_in_flight = None;
                }
                let Ok(Ok(usage)) = outcome else {
                    return;
                };
                if this.selected_session_id.as_ref() != Some(&session_id) {
                    return;
                }
                if this.token_usage != usage {
                    this.token_usage = usage;
                    cx.notify();
                }
            });
        }));
    }

    /// Schedules the one read that follows a throttled or in-flight request.
    pub(in crate::app) fn schedule_trailing_remote_token_usage(
        &mut self,
        session_id: VibexSessionId,
        wait: Duration,
        cx: &mut Context<Self>,
    ) {
        if self.remote_reads.route.is_none()
            || self.remote_reads.token_usage_trailing_task.is_some()
        {
            return;
        }
        // A read in flight answers soon; its trailing read waits out at least
        // one window so a stream of events cannot chain reads back to back.
        let wait = if wait.is_zero() {
            remote_read_pacing::REMOTE_TOKEN_USAGE_MIN_INTERVAL
        } else {
            wait
        };
        self.remote_reads.token_usage_trailing_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(wait).await;
                let _ = entity.update(cx, |this, cx| {
                    this.remote_reads.token_usage_trailing_task = None;
                    if this.selected_session_id.as_ref() == Some(&session_id) {
                        this.request_remote_token_usage(session_id, cx);
                    }
                });
            },
        ));
    }

    pub(in crate::app) fn rebuild_session_turn_usage_map(&mut self) {
        self.session_turn_usage_map = crate::turn_token_usage::build_turn_token_usage_map(
            self.conversation_turns_cache.as_slice(),
            self.session_turn_usage.as_slice(),
        );
    }

    pub(in crate::app) fn apply_session_turn_token_usage(
        &mut self,
        session_id: &VibexSessionId,
        turns: Vec<vibex_core::AgentSessionTurnTokenUsage>,
        cx: &mut Context<Self>,
    ) {
        let changed = if self.selected_session_id.as_ref() == Some(session_id) {
            if self.session_turn_usage.as_slice() == turns.as_slice() {
                false
            } else {
                self.session_turn_usage = Rc::new(turns);
                self.rebuild_session_turn_usage_map();
                self.timeline_turn_layout_signature_cache.clear();
                true
            }
        } else if self.session_view_exists(session_id) {
            self.with_session_view(session_id, |this| {
                if this.session_turn_usage.as_slice() == turns.as_slice() {
                    false
                } else {
                    this.session_turn_usage = Rc::new(turns);
                    this.rebuild_session_turn_usage_map();
                    this.timeline_turn_layout_signature_cache.clear();
                    true
                }
            })
        } else {
            false
        };
        if changed {
            self.notify_timeline_surface_views_only(cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn refresh_session_turn_token_usage(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let is_selected = self.selected_session_id.as_ref() == Some(session_id);
        if !is_selected && !self.session_view_exists(session_id) {
            return;
        }
        let tracked_session_id = session_id.clone();
        if !self
            .session_turn_usage_reads_in_flight
            .insert(tracked_session_id.clone())
        {
            self.session_turn_usage_reads_dirty
                .insert(tracked_session_id);
            return;
        }
        self.session_turn_usage_reads_dirty
            .remove(&tracked_session_id);
        let request_session_id = tracked_session_id.clone();
        if let Some(runtime) = self.local_authority() {
            cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let turns = cx
                        .background_spawn(async move {
                            runtime_session_turn_token_usage(&runtime, &request_session_id).ok()
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.session_turn_usage_reads_in_flight
                            .remove(&tracked_session_id);
                        let dirty = this
                            .session_turn_usage_reads_dirty
                            .remove(&tracked_session_id);
                        if let Some(turns) = turns {
                            this.apply_session_turn_token_usage(&tracked_session_id, turns, cx);
                        }
                        if dirty {
                            this.refresh_session_turn_token_usage(&tracked_session_id, cx);
                        }
                    });
                },
            )
            .detach();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.session_turn_usage_reads_in_flight
                .remove(&tracked_session_id);
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .session_turn_token_usage(request_session_id)
                .await
        });
        cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = this.update(cx, |this, cx| {
                    this.session_turn_usage_reads_in_flight
                        .remove(&tracked_session_id);
                    let dirty = this
                        .session_turn_usage_reads_dirty
                        .remove(&tracked_session_id);
                    if let Ok(Ok(turns)) = outcome {
                        this.apply_session_turn_token_usage(&tracked_session_id, turns, cx);
                    }
                    if dirty {
                        this.refresh_session_turn_token_usage(&tracked_session_id, cx);
                    }
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn refresh_visible_sessions_token_usage(&mut self, cx: &mut Context<Self>) {
        let mut session_ids: Vec<VibexSessionId> = Vec::new();
        if let Some(selected) = self.selected_session_id.clone() {
            session_ids.push(selected);
        }
        for key in self.visible_timeline_surface_keys() {
            if let Ok(session_id) = VibexSessionId::parse(key)
                && !session_ids.contains(&session_id)
            {
                session_ids.push(session_id);
            }
        }
        for session_id in session_ids {
            self.refresh_agent_token_usage(&session_id, cx);
            self.refresh_session_turn_token_usage(&session_id, cx);
        }
    }

    pub(in crate::app) fn sync_agent_generation_stats(&mut self, turn: &TimelineConversationTurn) {
        let now = Instant::now();
        let active_turn_output = self
            .token_usage
            .as_ref()
            .and_then(|usage| usage.active_turn.as_deref())
            .and_then(|active| active.output_tokens);
        let session_input = self
            .token_usage
            .as_ref()
            .and_then(|usage| usage.input_tokens);
        let session_output = self
            .token_usage
            .as_ref()
            .and_then(|usage| usage.output_tokens);
        let session_total = self
            .token_usage
            .as_ref()
            .and_then(|usage| usage.total_tokens);
        let session_context_used = self
            .token_usage
            .as_ref()
            .and_then(|usage| usage.context_window_used_tokens);
        let should_reset = self
            .agent_generation_stats
            .as_ref()
            .is_none_or(|stats| stats.turn_id != turn.id);
        if should_reset {
            let compaction_count = agent_generation_compaction_count(turn, &self.timeline.items);
            self.agent_generation_stats = Some(
                AgentGenerationStats::new(
                    turn.id.clone(),
                    turn.started_at_ms,
                    session_output,
                    compaction_count,
                )
                .with_baselines(session_input, session_total, session_context_used),
            );
        }

        let refreshed_compaction_count = self
            .agent_generation_stats
            .as_ref()
            .filter(|stats| stats.turn_id == turn.id)
            .and_then(|stats| {
                stats
                    .compaction_count
                    .is_none()
                    .then(|| agent_generation_compaction_count(turn, &self.timeline.items))
            });

        let Some(stats) = self.agent_generation_stats.as_mut() else {
            return;
        };
        if let Some(compaction_count) = refreshed_compaction_count {
            stats.compaction_count = Some(compaction_count);
        }
        let estimated_output_chars = *stats
            .estimated_output_chars
            .get_or_insert_with(|| estimated_agent_output_chars(turn).unwrap_or_default());
        let reported_tokens = if let Some(active_out) = active_turn_output.filter(|&v| v > 0) {
            Some(active_out)
        } else {
            match (session_output, stats.output_token_baseline) {
                (Some(current), Some(baseline)) => {
                    current.checked_sub(baseline).filter(|tokens| *tokens > 0)
                }
                (Some(current), None) if current > 0 => Some(current),
                _ => None,
            }
        };
        if let Some(reported) = reported_tokens
            && stats.last_reported_output_tokens != Some(reported)
        {
            stats.last_reported_output_tokens = Some(reported);
            stats.estimated_chars_at_last_report = estimated_output_chars;
        }
        let generated_tokens = if let Some(reported_tokens) = reported_tokens {
            Some(reported_tokens.saturating_add(stats.in_flight_estimated_output_tokens()))
        } else {
            (estimated_output_chars > 0)
                .then_some((estimated_output_chars as u64).saturating_add(3) / 4)
        };
        if generated_tokens == stats.last_generated_tokens {
            return;
        }
        if let Some(rate) = agent_generation_token_rate(
            stats.last_generated_tokens,
            generated_tokens,
            now.saturating_duration_since(stats.last_token_sample_at),
        ) {
            stats.tokens_per_second = Some(rate);
        }
        stats.last_generated_tokens = generated_tokens;
        stats.last_token_sample_at = now;
    }

    pub(in crate::app) fn record_agent_generation_streaming_delta(
        &mut self,
        update: &AgentStreamingCacheUpdate,
    ) {
        let Some(stats) = self.agent_generation_stats.as_mut() else {
            return;
        };
        if stats.turn_id != update.turn_id {
            return;
        }
        if let Some(estimated_output_chars) = stats.estimated_output_chars.as_mut() {
            *estimated_output_chars =
                estimated_output_chars.saturating_add(update.output_char_delta);
        }
    }

    pub(in crate::app) fn invalidate_agent_generation_output_estimate(&mut self) {
        if let Some(stats) = self.agent_generation_stats.as_mut() {
            stats.estimated_output_chars = None;
        }
    }

    pub(in crate::app) fn invalidate_agent_generation_compaction_count(&mut self) {
        if let Some(stats) = self.agent_generation_stats.as_mut() {
            stats.compaction_count = None;
        }
    }

    /// The session whose composer is being rendered.
    ///
    /// A split renders one composer per pane, and each pane follows its own
    /// borrowed view: the sidebar selection names the focused pane, not the one
    /// being drawn. The live timeline's session is the fallback for the frames
    /// before a view is borrowed.
    pub(in crate::app) fn composer_notice_session_id(&self) -> Option<VibexSessionId> {
        self.view_session_id
            .clone()
            .or_else(|| self.timeline.session_id.clone())
    }

    /// Whether a session has a turn in flight right now.
    ///
    /// The optimistic flag covers the gap between a dispatch and the snapshot
    /// that admits it; the snapshot covers a turn another client started.
    pub(in crate::app) fn session_has_live_turn(&self, session_key: &str) -> bool {
        self.pending_agent_turn_session_ids.contains(session_key)
            || self
                .registered_session(session_key)
                .is_some_and(|session| matches!(session.state, AgentSessionState::Running))
    }

    /// Moves a session's stall clock forward.
    ///
    /// Every live event is output of some kind — a token, a tool call, a
    /// terminal line — so this is exactly the "the turn is still doing
    /// something" signal the notice reads. A session with no turn in flight is
    /// not watched at all: there is no silence to report for a turn that ended.
    pub(in crate::app) fn note_turn_activity(&mut self, session_key: &str) {
        if !self.session_has_live_turn(session_key) {
            self.turn_stall_watches.remove(session_key);
            return;
        }
        let now_ms = unix_timestamp_ms();
        let watch = self
            .turn_stall_watches
            .entry(session_key.to_string())
            .or_insert(TurnStallWatch {
                last_activity_ms: now_ms,
                dismissed: false,
            });
        if now_ms > watch.last_activity_ms {
            watch.last_activity_ms = now_ms;
        }
        // Activity answers a closed notice: the reader dismissed one silent
        // stretch, and the turn producing something again is news even if it
        // goes quiet once more later.
        watch.dismissed = false;
    }

    /// Keeps a session's stall clock in step with an authoritative snapshot.
    ///
    /// A snapshot can be the first account of a turn this client did not start,
    /// so a running session with no clock gets one. A session that is not
    /// running any more — or is waiting on the reader, which is silence with a
    /// reason — stops being watched.
    pub(in crate::app) fn reconcile_turn_stall_watch(&mut self, session: &AgentSession) {
        let running = matches!(session.state, AgentSessionState::Running)
            || self.session_turn_pending(&session.id);
        if !running {
            self.clear_turn_stall_watch(session.id.as_str());
            return;
        }
        if !self.turn_stall_watches.contains_key(session.id.as_str()) {
            self.start_turn_stall_watch(session.id.as_str());
        }
    }

    /// Arms the stall clock for a turn that is starting.
    pub(in crate::app) fn start_turn_stall_watch(&mut self, session_key: &str) {
        self.turn_stall_watches.insert(
            session_key.to_string(),
            TurnStallWatch {
                last_activity_ms: unix_timestamp_ms(),
                dismissed: false,
            },
        );
    }

    /// Drops the stall clock for a turn that is over.
    pub(in crate::app) fn clear_turn_stall_watch(&mut self, session_key: &str) {
        self.turn_stall_watches.remove(session_key);
    }

    /// Closes the notice for the silence it is reporting.
    ///
    /// The dismissal lasts until the turn produces something or ends, so a
    /// reader who decides to keep waiting is not asked again about the same
    /// stretch of silence.
    pub(in crate::app) fn dismiss_turn_stall_watch(&mut self, session_key: &str) {
        if let Some(watch) = self.turn_stall_watches.get_mut(session_key) {
            watch.dismissed = true;
        }
    }

    /// Draws the notice above the composer while a live turn is silent.
    ///
    /// A turn is never cut for taking a long time, so the reader needs a way to
    /// judge one that has stopped producing anything: the notice names the
    /// silence and offers the two answers there are — stop the turn and carry on
    /// with a fresh one, or say that waiting is fine.
    pub(in crate::app) fn render_turn_stall_notice(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = self.composer_notice_session_id()?;
        // Waiting on the reader is silence with a reason: the request card, not
        // this notice, is what a turn parked on a permission or an input needs.
        if self
            .registered_session(session_id.as_str())
            .is_some_and(|session| matches!(session.state, AgentSessionState::NeedsInput))
        {
            return None;
        }
        if !self.session_has_live_turn(session_id.as_str()) {
            return None;
        }
        let watch = *self.turn_stall_watches.get(session_id.as_str())?;
        let now_ms = unix_timestamp_ms();
        if !turn_stall_notice_is_due(true, watch.last_activity_ms, watch.dismissed, now_ms) {
            return None;
        }
        let silence = format_compact_duration(watch.last_activity_ms, Some(now_ms));
        let label = turn_stall_notice_label(self.resolved_locale(), &silence);
        Some(
            h_flex()
                .id("turn-stall-notice")
                .w_full()
                .min_w_0()
                .flex_wrap()
                .flex_none()
                .items_center()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning.opacity(0.45))
                .bg(cx.theme().warning.opacity(0.08))
                .px_3()
                .py_2()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .small()
                        .text_color(cx.theme().warning),
                )
                .child(
                    div()
                        .min_w(px(180.0))
                        .flex_1()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(label),
                )
                .child(
                    Button::new("turn-stall-terminate")
                        .xsmall()
                        .primary()
                        .label(locale::text(
                            "Stop and continue",
                            "终止后继续任务",
                            "終止後繼續任務",
                        ))
                        .tooltip(locale::text(
                            "Stop this turn and continue the session from where it stopped",
                            "中断当前回合，并从这个位置继续任务",
                            "中斷目前回合，並從這個位置繼續任務",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.terminate_stalled_turn_and_continue(cx)
                        })),
                )
                .child(
                    Button::new("turn-stall-dismiss")
                        .xsmall()
                        .ghost()
                        .compact()
                        .size(px(28.0))
                        .icon(IconName::Close)
                        .tooltip(locale::text("Dismiss this notice", "关闭提示", "關閉提示"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(session_id) = this.composer_notice_session_id() {
                                this.dismiss_turn_stall_watch(session_id.as_str());
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// Stops a silent turn and starts a continuation in its place.
    ///
    /// The two halves are sequential on purpose: the runtime releases the old
    /// turn's lease only once it has unwound, and a continuation that raced it
    /// would be rejected as a turn already in flight. Interrupting first also
    /// keeps the reader's context — the continuation prompt is the same hidden
    /// one the Continue button sends, so the transcript gets the new turn
    /// without a fake user message.
    pub(in crate::app) fn terminate_stalled_turn_and_continue(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.composer_notice_session_id() else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        // The click is the notice's answer: it must not outlive it while the
        // interruption is in flight.
        self.dismiss_turn_stall_watch(session_id.as_str());
        if self.view_session_id.as_ref() == Some(&session_id) {
            self.agent_error = None;
        }
        self.set_session_turn_pending(&session_id, true);
        let turn_generation = self.begin_session_turn_generation(&session_id);
        self.mark_pending_turn_awaits_running_admission(&session_id);
        cx.notify();
        let continued_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut continue_started = false;
            let mut updated_at_ms_before_continue = None;
            let outcome: Result<(), vibex_backend::BackendError> = async {
                backend
                    .agent()
                    .interrupt(MutationRequest::new(session_id.clone()))
                    .await?;
                // The interrupted turn settles asynchronously. Ten seconds is
                // far more than a cancellation needs; if it somehow takes
                // longer the continuation is attempted anyway and the runtime's
                // own conflict is what the reader sees.
                for _ in 0..40 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    match backend.agent().open_session(session_id.clone()).await {
                        Ok(session) if session.state != AgentSessionState::Running => {
                            updated_at_ms_before_continue = Some(session.updated_at_ms);
                            break;
                        }
                        Ok(session) => {
                            updated_at_ms_before_continue = Some(session.updated_at_ms);
                            continue;
                        }
                        Err(_) => break,
                    }
                }
                continue_started = true;
                backend
                    .agent()
                    .continue_turn(MutationRequest::new(ContinueAgentTurnRequest {
                        session_id: session_id.clone(),
                        correlation_id: None,
                    }))
                    .await
                    .map(|_| ())?;
                Ok(())
            }
            .await;
            let session = backend.agent().open_session(session_id.clone()).await.ok();
            (
                outcome,
                session,
                continue_started,
                updated_at_ms_before_continue,
            )
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let joined = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_turn_generation(&continued_session_id) != turn_generation {
                        cx.notify();
                        return;
                    }
                    let (outcome, session, continue_started, updated_at_ms_before_continue) =
                        match joined {
                            Ok(tuple) => tuple,
                            Err(error) => {
                                this.set_session_turn_pending(&continued_session_id, false);
                                let hint = locale::text(
                                    "Stopping and continuing the turn failed",
                                    "终止并继续任务失败",
                                    "終止並繼續任務失敗",
                                );
                                this.agent_error = Some(format!("{hint}: {error}"));
                                cx.notify();
                                return;
                            }
                        };
                    let timeout_harmless = continue_started
                        && matches!(
                            &outcome,
                            Err(error)
                                if remote_turn_timeout_is_harmless_for_continue(
                                    &error.code,
                                    updated_at_ms_before_continue,
                                    session.as_ref(),
                                )
                        );
                    if let Some(session) = session {
                        this.upsert_session_snapshot(session);
                        this.reconcile_sidebar_state();
                        this.publish_sidebar_invalidation();
                    }
                    this.set_session_turn_pending(&continued_session_id, false);
                    this.sync_auto_continue_for_session(&continued_session_id, cx);
                    match outcome {
                        Ok(()) => {
                            if this.view_session_id.as_ref() == Some(&continued_session_id) {
                                this.refresh_selected_agent_timeline(cx);
                            }
                        }
                        Err(_) if timeout_harmless => {
                            if this.view_session_id.as_ref() == Some(&continued_session_id) {
                                this.refresh_selected_agent_timeline(cx);
                            }
                        }
                        Err(error) => {
                            let hint = locale::text(
                                "Stopping and continuing the turn failed",
                                "终止并继续任务失败",
                                "終止並繼續任務失敗",
                            );
                            this.agent_error =
                                Some(format!("{hint}: {}", backend_error_to_vibex(error)));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Draws the failover prompt above the composer.
    ///
    /// It sits with the generation status because it describes the same turn:
    /// the request that is running, and which Provider will answer it.
    pub(in crate::app) fn render_failover_prompt(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let countdown = self.failover_countdown.as_ref()?.clone();
        let locale = self.resolved_locale();
        let label = failover_prompt_label(
            locale,
            &countdown.prompt.model,
            &countdown.prompt.from_name,
            &countdown.prompt.to_name,
            countdown.remaining_seconds,
        );
        Some(
            h_flex()
                .id("failover-prompt")
                .w_full()
                .flex_none()
                .items_center()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().danger.opacity(0.35))
                .bg(cx.theme().danger.opacity(0.08))
                .px_3()
                .py_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(label),
                )
                .child(
                    Button::new("failover-stay")
                        .xsmall()
                        .ghost()
                        .label(locale::text("Stay", "保持当前", "保持目前"))
                        .tooltip(locale::text(
                            "Keep this conversation on the Provider that failed",
                            "让这个对话继续使用出错的供应商",
                            "讓這個對話繼續使用出錯的供應商",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.answer_failover(vibex_core::GatewayFailoverAnswer::Stay, cx)
                        })),
                )
                .child(
                    Button::new("failover-switch")
                        .xsmall()
                        .primary()
                        .label(locale::text("Switch now", "立即切换", "立即切換"))
                        .tooltip(locale::text(
                            "Switch this conversation to the next Provider",
                            "把这个对话切换到下一个供应商",
                            "把這個對話切換到下一個供應商",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.answer_failover(vibex_core::GatewayFailoverAnswer::Switch, cx)
                        })),
                )
                .child(
                    Button::new("failover-always")
                        .xsmall()
                        .ghost()
                        .label(locale::text(
                            "Always switch",
                            "总是自动切换",
                            "總是自動切換",
                        ))
                        .tooltip(locale::text(
                            "Switch automatically from now on, without asking",
                            "以后自动切换，不再询问",
                            "以後自動切換，不再詢問",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.answer_failover(
                                vibex_core::GatewayFailoverAnswer::AlwaysSwitch,
                                cx,
                            )
                        })),
                )
                .into_any_element(),
        )
    }

    /// Draws switches that already happened, newest first.
    ///
    /// They are quiet: no border, no colour, no buttons. A switch is news, not
    /// a problem to act on, and the conversation should not be pushed aside for
    /// it the way a prompt is.
    pub(in crate::app) fn render_failover_notices(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.failover_notices.is_empty() {
            return None;
        }
        let mut column = v_flex().w_full().flex_none().gap_1();
        for notice in &self.failover_notices {
            column = column.child(
                div()
                    .w_full()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(notice.message.clone()),
            );
        }
        Some(column.into_any_element())
    }

    pub(in crate::app) fn render_agent_generation_status(
        &mut self,
        session_running: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ui_state.session.show_agent_generation_status {
            self.agent_generation_stats = None;
            return None;
        }
        if !session_running {
            self.agent_generation_stats = None;
            return None;
        }
        let Some(turn) = self
            .conversation_turns_cache
            .iter()
            .rev()
            .find(|turn| !timeline_turn_finished(turn))
            .cloned()
        else {
            self.agent_generation_stats = None;
            return None;
        };
        self.sync_agent_generation_stats(&turn);
        let (started_at_ms, tokens_per_second) = self
            .agent_generation_stats
            .as_ref()
            .map(|stats| (stats.started_at_ms, stats.tokens_per_second))?;
        let locale = self.resolved_locale();
        // The bar states the turn's phase from the fixed vocabulary and never
        // the runtime's own line: that line carries the model's half-written
        // reasoning, and a cut sentence of it belongs to the timeline's pending
        // row rather than to a status bar that must read as a phase.
        let phase_label = agent_generation_status_label(&turn, locale);
        // What the turn is waiting on, read from its rows: the subagent, the
        // retry, the running call, or the background work holding it open.
        // The task list is only read when nothing in the turn explains it.
        let wait_reason = turn_wait_reason(&turn, &self.timeline.items, || {
            active_collaborations(&self.timeline.items)
        })
        .map(|reason| turn_wait_reason_text(&reason));
        let duration = format_compact_duration(started_at_ms, None);
        let tool_count = agent_generation_tool_call_count(&turn);
        let compaction_count = self
            .agent_generation_stats
            .as_ref()
            .and_then(|stats| stats.compaction_count)
            .unwrap_or_default();
        let mut file_changes = self.agent_turn_file_changes_cached(&turn).as_ref().clone();
        if let Some(session) = self.view_session().cloned()
            && let Some(status) = self.code_git_status_snapshot.borrow().as_deref()
            && status.workspace_id == session.workspace_id
        {
            apply_git_status_to_turn_file_changes(&mut file_changes, status);
        }
        let (added_lines, removed_lines) =
            turn_file_changes_line_counts(&file_changes).unwrap_or_default();
        let agent_id = self
            .view_runtime_selection()
            .map(|selection| selection.agent_id)
            .or_else(|| self.view_session().map(|session| session.agent_id.clone()))?;
        let agent_label = runtime_agent_label(&self.agent_snapshots, &agent_id);
        let agent_identity = self
            .agent_snapshots
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(agent_brand_identity)
            .unwrap_or_else(|| agent_id.to_string());
        let muted_foreground = cx.theme().muted_foreground;
        let separator = || {
            div()
                .flex_none()
                .text_color(muted_foreground.opacity(0.72))
                .child("·")
        };
        let tool_label = match locale {
            locale::ResolvedLocale::En => format!("{tool_count} tool calls"),
            locale::ResolvedLocale::ZhCn => format!("{tool_count} 次工具调用"),
            locale::ResolvedLocale::ZhTw => format!("{tool_count} 次工具呼叫"),
            _ => format!("{tool_count} tool calls"),
        };
        let compaction_label = match locale {
            locale::ResolvedLocale::En => format!(
                "{compaction_count} {}",
                if compaction_count == 1 {
                    "compaction"
                } else {
                    "compactions"
                }
            ),
            locale::ResolvedLocale::ZhCn => format!("{compaction_count} 次压缩"),
            locale::ResolvedLocale::ZhTw => format!("{compaction_count} 次壓縮"),
            _ => format!(
                "{compaction_count} {}",
                if compaction_count == 1 {
                    "compaction"
                } else {
                    "compactions"
                }
            ),
        };
        let tokens_per_second = tokens_per_second.map(format_generation_speed);
        let live_stats_inputs = self.agent_generation_stats.as_ref().map(|stats| {
            crate::turn_token_usage::LiveTurnGenerationInputs {
                input_token_baseline: stats.input_token_baseline,
                output_token_baseline: stats.output_token_baseline,
                total_token_baseline: stats.total_token_baseline,
                context_used_baseline: stats.context_used_baseline,
                estimated_output_chars: stats.estimated_output_chars,
                in_flight_estimated_output_tokens: stats.in_flight_estimated_output_tokens(),
            }
        });
        let live_tokens = crate::turn_token_usage::resolve_live_turn_token_display(
            self.token_usage.as_ref(),
            live_stats_inputs,
        );
        let (fallback_input, fallback_output, fallback_cache) = self.agent_token_usage_metrics();
        let input_tokens = live_tokens.input_tokens.or_else(|| {
            self.token_usage
                .as_ref()
                .is_some_and(|u| u.active_turn.is_none())
                .then_some(fallback_input)
                .flatten()
                .filter(|_| !live_tokens.has_any_metric())
        });
        let output_tokens = live_tokens.output_tokens.or_else(|| {
            self.token_usage
                .as_ref()
                .is_some_and(|u| u.active_turn.is_none())
                .then_some(fallback_output)
                .flatten()
                .filter(|_| !live_tokens.has_any_metric())
        });
        let cache_rate = live_tokens.cache_rate_pct.or_else(|| {
            self.token_usage
                .as_ref()
                .is_some_and(|u| u.active_turn.is_none())
                .then_some(fallback_cache)
                .flatten()
                .filter(|_| !live_tokens.has_any_metric())
        });
        let total_only_tokens = if input_tokens.is_some() {
            None
        } else {
            live_tokens.total_only_tokens
        };
        let output_is_estimated =
            live_tokens.output_is_estimated && live_tokens.output_tokens.is_some();
        let token_tooltip =
            crate::turn_token_usage::format_live_turn_token_tooltip(&live_tokens, locale);
        let has_token_tooltip = !token_tooltip.is_empty();
        let turn_id_for_tokens = turn.id.clone();
        Some(
            h_flex()
                .id("agent-generation-status")
                .w_full()
                .h(px(24.0))
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_xs()
                .text_color(muted_foreground)
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "agent-generation-logo:{}",
                            turn.id
                        )))
                        .size(px(16.0))
                        .flex_none()
                        .child(runtime_agent_icon(&agent_identity))
                        .tooltip(move |window, cx| {
                            Tooltip::new(agent_label.clone()).build(window, cx)
                        }),
                )
                .child(phase_label)
                .when_some(wait_reason, |this, reason| {
                    this.child(separator()).child(
                        div()
                            .id(SharedString::from(format!(
                                "agent-generation-wait-reason:{}",
                                turn.id
                            )))
                            .min_w_0()
                            .max_w(px(320.0))
                            .truncate()
                            .child(reason.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(reason.clone()).build(window, cx)
                            }),
                    )
                })
                .child(separator())
                .child(duration)
                .when(tool_count > 0, |this| {
                    this.child(separator()).child(tool_label)
                })
                .when(added_lines > 0 || removed_lines > 0, |this| {
                    this.child(separator())
                        .when(added_lines > 0, |this| {
                            this.child(
                                div()
                                    .text_color(cx.theme().success)
                                    .child(format!("+{added_lines}")),
                            )
                        })
                        .when(removed_lines > 0, |this| {
                            this.child(
                                div()
                                    .text_color(cx.theme().danger)
                                    .child(format!("-{removed_lines}")),
                            )
                        })
                })
                .when(compaction_count > 0, |this| {
                    this.child(separator()).child(compaction_label)
                })
                .when_some(total_only_tokens, |this, tokens| {
                    let tip = token_tooltip.clone();
                    this.child(separator()).child(
                        div()
                            .id(SharedString::from(format!(
                                "agent-generation-tokens-total:{turn_id_for_tokens}"
                            )))
                            .flex_none()
                            .font_features(tabular_numerals())
                            .child(crate::turn_token_usage::format_tokens_short(tokens))
                            .when(has_token_tooltip, |el| {
                                el.tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                            }),
                    )
                })
                .when_some(input_tokens, |this, tokens| {
                    let tip = token_tooltip.clone();
                    this.child(separator()).child(
                        h_flex()
                            .id(SharedString::from(format!(
                                "agent-generation-tokens-in:{turn_id_for_tokens}"
                            )))
                            .items_center()
                            .gap(px(2.0))
                            .font_features(tabular_numerals())
                            .child(Icon::new(IconName::ArrowUp).size(px(12.0)))
                            .child(format_compact_tokens(tokens))
                            .when(has_token_tooltip, |el| {
                                el.tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                            }),
                    )
                })
                .when_some(output_tokens, |this, tokens| {
                    let tip = token_tooltip.clone();
                    let label = if output_is_estimated {
                        format!("~{}", format_compact_tokens(tokens))
                    } else {
                        format_compact_tokens(tokens)
                    };
                    this.child(separator()).child(
                        h_flex()
                            .id(SharedString::from(format!(
                                "agent-generation-tokens-out:{turn_id_for_tokens}"
                            )))
                            .items_center()
                            .gap(px(2.0))
                            .font_features(tabular_numerals())
                            .child(Icon::new(IconName::ArrowDown).size(px(12.0)))
                            .child(label)
                            .when(has_token_tooltip, |el| {
                                el.tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                            }),
                    )
                })
                .when_some(cache_rate, |this, rate| {
                    let tip = token_tooltip.clone();
                    this.child(separator()).child(
                        div()
                            .id(SharedString::from(format!(
                                "agent-generation-tokens-cache:{turn_id_for_tokens}"
                            )))
                            .flex_none()
                            .font_features(tabular_numerals())
                            .child(format!("{rate}%"))
                            .when(has_token_tooltip, |el| {
                                el.tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                            }),
                    )
                })
                .when_some(tokens_per_second, |this, speed| {
                    this.child(separator()).child(
                        // The rate changes every second, so its cell is a
                        // fixed width the number is right-aligned inside: a
                        // value losing a digit grows leftwards instead of
                        // pulling the rest of the bar with it.
                        div()
                            .flex_none()
                            .min_w(AGENT_GENERATION_SPEED_WIDTH)
                            .justify_end()
                            .text_right()
                            .font_features(tabular_numerals())
                            .child(speed),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::app) fn agent_token_usage_metrics(
        &self,
    ) -> (Option<u64>, Option<u64>, Option<u32>) {
        let usage = self.token_usage.as_ref();
        let input_tokens = usage.and_then(|usage| {
            usage.input_tokens.map(|raw_input| {
                crate::usage::uncached_input_tokens_without_cache_double_count(
                    raw_input,
                    usage.cached_read_tokens.unwrap_or(0),
                    usage.cached_write_tokens.unwrap_or(0),
                    usage.output_tokens.unwrap_or(0),
                    usage.total_tokens,
                )
            })
        });
        let output_tokens = usage.and_then(|usage| usage.output_tokens);
        let cache_rate = usage.and_then(cache_hit_fraction).map(token_usage_percent);
        (input_tokens, output_tokens, cache_rate)
    }

    /// The cascade projection for `selection`, rebuilt only when the catalog or
    /// the selection it describes actually changed.
    ///
    /// A session group renders a composer per pane, and every pane whose session
    /// shares a selection wants the same projection. Deriving it allocates a
    /// label for every choice in the catalog, so it is worth sharing.
    ///
    /// The memo holds one entry per distinct selection a split is showing. A
    /// single slot thrashed as soon as two panes selected different runtimes:
    /// each pane replaced the other's entry and every pane rebuilt the whole
    /// projection on every frame.
    pub(in crate::app) fn runtime_cascade_projection_for(
        &mut self,
        catalog: &Arc<SessionRuntimeOptionCatalog>,
        selection: &SessionRuntimeSelection,
    ) -> Rc<RuntimeCascadeProjection> {
        if let Some(index) = self.runtime_cascade_projection.iter().position(
            |(cached_catalog, cached_selection, _)| {
                Arc::ptr_eq(cached_catalog, catalog) && cached_selection == selection
            },
        ) {
            let entry = self.runtime_cascade_projection.remove(index);
            let projection = entry.2.clone();
            self.runtime_cascade_projection.push(entry);
            return projection;
        }
        let projection = Rc::new(RuntimeCascadeProjection::from_catalog(catalog, selection));
        self.runtime_cascade_projection.push((
            catalog.clone(),
            selection.clone(),
            projection.clone(),
        ));
        if self.runtime_cascade_projection.len() > RUNTIME_CASCADE_PROJECTION_MEMO_LIMIT {
            self.runtime_cascade_projection.remove(0);
        }
        projection
    }

    pub(in crate::app) fn selected_runtime_selection(&self) -> Option<SessionRuntimeSelection> {
        let session_id = self.selected_session_id.clone()?;
        self.runtime_selection_for_session(&session_id)
    }

    /// The runtime selection the borrowed view renders.
    ///
    /// A group pane renders its own session's runtime controls while the
    /// sidebar still selects the focused pane's session, so the lookup has to
    /// follow the borrowed view rather than the selection.
    pub(in crate::app) fn view_runtime_selection(&self) -> Option<SessionRuntimeSelection> {
        let session_id = self.view_session_id.clone()?;
        self.runtime_selection_for_session(&session_id)
    }

    /// The `@Agent` chip the composer's runtime controls are tuning, if any.
    ///
    /// Reads the draft's tokens and the caret. `None` means the controls belong
    /// to the session, which is the ordinary state and the one every caller
    /// predating delegation assumes.
    pub(in crate::app) fn composer_delegation_subject(&self, cx: &App) -> Option<VibexUseMention> {
        self.delegation_subject_for(ComposerTarget::Session, cx)
    }

    /// The `@Agent` chip the runtime controls are tuning in one composer.
    ///
    /// Both composers have the same controls and the same kind of chip, so both
    /// derive their subject the same way. A new-session draft that addresses a
    /// collaborator used to ignore the chip entirely: the page's controls
    /// always described the Agent being started, so tuning a chip there changed
    /// nothing the reader could see.
    pub(in crate::app) fn delegation_subject_for(
        &self,
        target: ComposerTarget,
        cx: &App,
    ) -> Option<VibexUseMention> {
        let input = self.input_for_composer_target(target)?;
        let input = input.read(cx);
        delegation_edit_subject(input.tokens(), input.cursor())
    }

    /// The byte range of the chip one composer's controls are tuning.
    ///
    /// The renderer cannot see the caret, so the caret's verdict is resolved
    /// here, once per frame, and handed to it. That keeps the chip's highlight
    /// and the controls pointed at exactly the same chip.
    pub(in crate::app) fn delegation_chip_range_for(
        &self,
        target: ComposerTarget,
        cx: &App,
    ) -> Option<std::ops::Range<usize>> {
        self.delegation_subject_for(target, cx)?;
        let input = self.input_for_composer_target(target)?;
        let input = input.read(cx);
        let cursor = input.cursor();
        input
            .tokens()
            .iter()
            .map(|span| span.range())
            .find(|range| delegation_chip_is_active(range, cursor))
    }

    /// The selection one composer's runtime controls should show.
    pub(in crate::app) fn composer_runtime_selection_for(
        &self,
        target: ComposerTarget,
        cx: &App,
    ) -> Option<SessionRuntimeSelection> {
        if let Some(mention) = self.delegation_subject_for(target, cx) {
            return self
                .runtime_catalog
                .as_deref()
                .and_then(|catalog| delegation_chip_selection(catalog, &mention));
        }
        match target {
            ComposerTarget::Session => self.view_runtime_selection(),
            ComposerTarget::NewSession => self.new_session_runtime_selection.clone(),
        }
    }

    /// The runtime selection the session composer's controls should show.
    ///
    /// A draft that is tuning a collaborator shows that collaborator's
    /// selection; otherwise it shows the session's.
    pub(in crate::app) fn composer_runtime_selection(
        &self,
        cx: &App,
    ) -> Option<SessionRuntimeSelection> {
        self.composer_runtime_selection_for(ComposerTarget::Session, cx)
    }

    /// The runtime selection a session renders, selected or not.
    pub(in crate::app) fn runtime_selection_for_session(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<SessionRuntimeSelection> {
        self.optimistic_runtime_selections
            .get(session_id.as_str())
            .cloned()
            .or_else(|| {
                // The live selection lives in the view that owns the session:
                // the borrowed one for the session being rendered, the stored
                // one otherwise. Reading the borrowed view for any other
                // session would hand a pane the focused pane's Agent.
                if self.view_session_id.as_ref() == Some(session_id) {
                    self.runtime_selection
                        .as_ref()
                        .map(|state| state.desired.clone())
                } else {
                    self.session_views
                        .get(session_id.as_str())
                        .and_then(|view| view.runtime_selection.as_ref())
                        .map(|state| state.desired.clone())
                }
            })
            .or_else(|| {
                // Imported sessions predate runtime selection state. They are
                // still usable: synthesize a choice from the catalog so the
                // composer renders the cascade and sending initializes the
                // session with the displayed selection.
                if self
                    .runtime_selection_uninitialized_sessions
                    .contains(session_id.as_str())
                {
                    self.fallback_runtime_selection_for(session_id)
                } else {
                    None
                }
            })
    }

    /// Resolves the runtime selection for a session that a paired client asked
    /// this shell to enqueue or schedule a message for.
    ///
    /// A session started or active on mobile may never have been opened in a
    /// desktop pane yet, so `runtime_selection_for_session` has no view cache
    /// for it. Fall back to the local authority's durable runtime state and
    /// then the catalog fallback so remote queued sends are not silently dropped.
    pub(super) fn runtime_selection_for_queued_session(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<SessionRuntimeSelection> {
        self.runtime_selection_for_session(session_id)
            .or_else(|| {
                self.local_authority()
                    .and_then(|runtime| {
                        runtime
                            .agent()
                            .runtime_selection()
                            .get_selection_state(session_id)
                            .ok()
                    })
                    .map(|state| state.desired)
            })
            .or_else(|| self.fallback_runtime_selection_for(session_id))
    }

    pub(in crate::app) fn selected_session_runtime_uninitialized(&self) -> bool {
        self.view_session_id
            .as_ref()
            .or(self.selected_session_id.as_ref())
            .is_some_and(|session_id| {
                self.runtime_selection_uninitialized_sessions
                    .contains(session_id.as_str())
            })
    }

    pub(in crate::app) fn fallback_runtime_selection_for(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<SessionRuntimeSelection> {
        if let Some(cloned_hint) = self
            .cloned_preferred_runtime_selections
            .get(session_id.as_str())
            .cloned()
        {
            return Some(cloned_hint);
        }
        let session = self.registered_session(session_id.as_str())?;
        let agent_id = session.agent_id.clone();
        let catalog = self.runtime_catalog.as_ref()?;
        let preferred = self
            .ui_state
            .composer
            .runtime_selections_by_agent
            .get(&agent_id)
            .or_else(|| {
                self.ui_state
                    .composer
                    .fallback_runtime_selection_for_agent(&agent_id)
            });
        new_session_runtime_selection_for_agent(catalog, Some(&agent_id), preferred).or_else(|| {
            catalog
                .options
                .iter()
                .find(|option| option.selection.agent_id == agent_id)
                .map(|option| option.selection.clone())
        })
    }

    pub(in crate::app) fn active_runtime_controls_pending(&self) -> bool {
        runtime_selection_cancellation_is_pending(
            self.view_session_id
                .as_ref()
                .or(self.selected_session_id.as_ref()),
            &self.runtime_selection_cancellations_in_flight,
        )
    }

    /// Retains one more unsent message for its session.
    ///
    /// The store keeps every row whose send has not been answered yet, in the
    /// order the reader sent them. A refused send never produces the
    /// authoritative row that would retire it, so replacing the session's slot
    /// deleted the only copy of a message the reader had just written.
    pub(in crate::app) fn install_optimistic_user_message(
        &mut self,
        message: OptimisticUserMessage,
    ) {
        let session_id = message.session_id.clone();
        let rows = self
            .optimistic_user_messages
            .entry(session_id.as_str().to_string())
            .or_default();
        // A second projection for the same submission is the same message, not
        // a new one: the send paths re-install when a queue entry is dispatched
        // after its install site already ran.
        let settled_epochs = &mut self.settled_optimistic_item_epochs;
        if let Some(key) = message.message_idempotency_key.as_deref() {
            rows.retain(|row| {
                let remove = row.message_idempotency_key.as_deref() == Some(key);
                if remove {
                    settled_epochs.remove(&row.item_id);
                }
                !remove
            });
        }
        rows.push(message);
        if self.selected_session_id.as_ref() == Some(&session_id) {
            self.invalidate_timeline_render_caches();
            self.rebuild_timeline_sizes();
            // A sent message is the newest turn the reader has to see, so the
            // timeline follows it even when they had scrolled away first.
            self.focus_timeline_on_sent_message();
        }
    }

    /// Removes the unsent row that speaks for one durable submission.
    ///
    /// Keyed rather than session-wide: the reader's other unsent messages — the
    /// earlier send the runtime refused, in particular — are not this
    /// submission's to discard.
    pub(in crate::app) fn discard_optimistic_user_message(
        &mut self,
        session_id: &VibexSessionId,
        message_idempotency_key: &str,
    ) -> bool {
        let Some(rows) = self.optimistic_user_messages.get_mut(session_id.as_str()) else {
            return false;
        };
        let before = rows.len();
        let settled_epochs = &mut self.settled_optimistic_item_epochs;
        rows.retain(|row| {
            let remove = row.message_idempotency_key.as_deref() == Some(message_idempotency_key);
            if remove {
                settled_epochs.remove(&row.item_id);
            }
            !remove
        });
        let removed = rows.len() != before;
        if rows.is_empty() {
            self.optimistic_user_messages.remove(session_id.as_str());
        }
        if removed && self.selected_session_id.as_ref() == Some(session_id) {
            self.invalidate_timeline_render_caches();
            self.rebuild_timeline_sizes();
        }
        removed
    }

    /// Drops a single unsent row identified by its synthetic timeline item id.
    ///
    /// Native steering rows have no durable `message_idempotency_key`, so when
    /// a steer request falls back to interrupt + resend this removes only the
    /// tentative row it installed.
    pub(in crate::app) fn discard_optimistic_user_message_by_item_id(
        &mut self,
        session_id: &VibexSessionId,
        item_id: &TimelineItemId,
    ) -> bool {
        self.settled_optimistic_item_epochs.remove(item_id);
        let Some(rows) = self.optimistic_user_messages.get_mut(session_id.as_str()) else {
            return false;
        };
        let before = rows.len();
        rows.retain(|row| &row.item_id != item_id);
        let removed = rows.len() != before;
        if rows.is_empty() {
            self.optimistic_user_messages.remove(session_id.as_str());
        }
        if removed && self.selected_session_id.as_ref() == Some(session_id) {
            self.invalidate_timeline_render_caches();
            self.rebuild_timeline_sizes();
        }
        removed
    }

    /// Drops every unsent row of a session, for the paths that remove the
    /// session itself rather than one message.
    pub(in crate::app) fn discard_optimistic_user_messages(
        &mut self,
        session_id: &VibexSessionId,
    ) -> bool {
        let Some(removed_rows) = self.optimistic_user_messages.remove(session_id.as_str()) else {
            return false;
        };
        for row in removed_rows {
            self.settled_optimistic_item_epochs.remove(&row.item_id);
        }
        if self.selected_session_id.as_ref() == Some(session_id) {
            self.invalidate_timeline_render_caches();
            self.rebuild_timeline_sizes();
        }
        true
    }

    pub(super) fn current_optimistic_settle_epoch(&self) -> u64 {
        self.optimistic_settle_epoch
    }

    pub(in crate::app) fn next_optimistic_settle_epoch(&mut self) -> u64 {
        self.optimistic_settle_epoch = self.optimistic_settle_epoch.wrapping_add(1).max(1);
        self.optimistic_settle_epoch
    }

    /// Marks a durable optimistic user message as settled on the authority
    /// (completed or delivered to the provider).
    ///
    /// If the session's loaded timeline already confirms the row or has
    /// paginated past its send sequence, the optimistic row is discarded
    /// immediately. Otherwise it stays visible until an authoritative timeline
    /// load started after this settlement installs (or confirms it earlier),
    /// preventing both premature flicker and permanent ghost rows.
    pub(in crate::app) fn mark_optimistic_user_message_settled(
        &mut self,
        session_id: &VibexSessionId,
        message_idempotency_key: &str,
    ) -> bool {
        let Some(rows) = self.optimistic_user_messages.get(session_id.as_str()) else {
            return false;
        };
        let matching_indices: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                (row.message_idempotency_key.as_deref() == Some(message_idempotency_key))
                    .then_some(index)
            })
            .collect();
        if matching_indices.is_empty() {
            return false;
        }
        let matching_item_ids: Vec<TimelineItemId> = matching_indices
            .iter()
            .map(|&index| rows[index].item_id.clone())
            .collect();
        let can_discard_now = matching_indices.iter().all(|&index| {
            let row = &rows[index];
            self.session_view_has_paginated_past(session_id, row.after_sequence)
                || self
                    .session_view_timeline(session_id)
                    .is_some_and(|timeline| !confirmed_optimistic_rows(&[row], timeline).is_empty())
        });
        let epoch = self.next_optimistic_settle_epoch();
        for item_id in matching_item_ids {
            self.settled_optimistic_item_epochs.insert(item_id, epoch);
        }
        if can_discard_now {
            return self.discard_optimistic_user_message(session_id, message_idempotency_key);
        }
        false
    }

    /// Marks a synthetic-id optimistic row (such as a natively steered
    /// message) as accepted by the authority.
    pub(in crate::app) fn mark_optimistic_user_message_settled_by_item_id(
        &mut self,
        session_id: &VibexSessionId,
        item_id: &TimelineItemId,
    ) -> bool {
        let can_discard_now = {
            let Some(rows) = self.optimistic_user_messages.get(session_id.as_str()) else {
                return false;
            };
            let Some(row) = rows.iter().find(|row| &row.item_id == item_id) else {
                return false;
            };
            self.session_view_has_paginated_past(session_id, row.after_sequence)
                || self
                    .session_view_timeline(session_id)
                    .is_some_and(|timeline| !confirmed_optimistic_rows(&[row], timeline).is_empty())
        };
        let epoch = self.next_optimistic_settle_epoch();
        self.settled_optimistic_item_epochs
            .insert(item_id.clone(), epoch);
        if can_discard_now {
            return self.discard_optimistic_user_message_by_item_id(session_id, item_id);
        }
        false
    }

    pub(in crate::app) fn reconcile_optimistic_user_message(&mut self) -> bool {
        self.reconcile_optimistic_user_message_with_load_epoch(None)
    }

    pub(super) fn reconcile_optimistic_user_message_after_load(
        &mut self,
        settled_epoch_at_load_start: u64,
    ) -> bool {
        self.reconcile_optimistic_user_message_with_load_epoch(Some(settled_epoch_at_load_start))
    }

    pub(in crate::app) fn reconcile_optimistic_user_message_with_load_epoch(
        &mut self,
        load_settled_epoch: Option<u64>,
    ) -> bool {
        let Some(session_id) = self
            .timeline
            .session_id
            .clone()
            .or_else(|| self.view_session_id.clone())
            .or_else(|| self.selected_session_id.clone())
        else {
            return false;
        };
        let Some(mut rows) = self.optimistic_user_messages.remove(session_id.as_str()) else {
            return false;
        };
        // Rows retire one at a time, each against the authoritative row it
        // actually produced — or once settled and overtaken by pagination or an
        // authoritative reload started after settlement. Dropping the whole
        // slot on one match took the older, still-unsent message with it — the
        // same loss the single-slot store caused on install.
        let before = rows.len();
        let confirmed = confirmed_optimistic_rows(&rows.iter().collect::<Vec<_>>(), &self.timeline);
        let first_window_sequence = self
            .timeline_has_older
            .then(|| self.timeline.items.first().map(|item| item.sequence))
            .flatten();
        let settled_epochs = &mut self.settled_optimistic_item_epochs;
        let mut index = 0;
        rows.retain(|row| {
            let row_settled_epoch = settled_epochs.get(&row.item_id).copied();
            let paginated_past_settled = row_settled_epoch.is_some()
                && first_window_sequence
                    .is_some_and(|first_sequence| first_sequence > row.after_sequence);
            let superseded_by_post_settle_load = load_settled_epoch.is_some_and(|load_epoch| {
                row_settled_epoch.is_some_and(|row_epoch| row_epoch <= load_epoch)
            });
            let retire = confirmed.contains(&index)
                || paginated_past_settled
                || superseded_by_post_settle_load;
            if retire {
                settled_epochs.remove(&row.item_id);
            }
            index += 1;
            !retire
        });
        let reconciled = rows.len() != before;
        if !rows.is_empty() {
            self.optimistic_user_messages
                .insert(session_id.as_str().to_string(), rows);
        }
        if reconciled {
            self.invalidate_timeline_render_caches();
        }
        reconciled
    }

    pub(super) fn reconcile_pending_user_message_edit(&mut self) -> bool {
        let superseded = self
            .pending_user_message_edit
            .as_ref()
            .is_some_and(|edit| edit.is_superseded_by(&self.timeline));
        if superseded {
            self.pending_user_message_edit = None;
        }
        superseded
    }

    pub(in crate::app) fn clear_pending_user_message_edit(
        &mut self,
        session_id: &VibexSessionId,
        user_sequence: i64,
        submitted_at_ms: i64,
    ) -> bool {
        let matches = |edit: &PendingUserMessageEdit| {
            edit.source_session_id == *session_id
                && edit.user_sequence == user_sequence
                && edit.submitted_at_ms == submitted_at_ms
        };
        if self.view_session_id.as_ref() == Some(session_id)
            || self.timeline.session_id.as_ref() == Some(session_id)
        {
            if self
                .view
                .pending_user_message_edit
                .as_ref()
                .is_some_and(matches)
            {
                self.view.pending_user_message_edit = None;
                self.view.conversation_turns_cache_key = None;
                return true;
            }
            return false;
        }
        if let Some(view) = self.session_views.get_mut(session_id.as_str())
            && view.pending_user_message_edit.as_ref().is_some_and(matches)
        {
            view.pending_user_message_edit = None;
            view.conversation_turns_cache_key = None;
            return true;
        }
        false
    }

    pub(in crate::app) fn session_view_timeline(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<&TimelineModel> {
        if self.timeline.session_id.as_ref() == Some(session_id)
            || self.view_session_id.as_ref() == Some(session_id)
        {
            return Some(&self.timeline);
        }
        self.session_views
            .get(session_id.as_str())
            .map(|view| &view.timeline)
    }

    pub(in crate::app) fn session_view_has_paginated_past(
        &self,
        session_id: &VibexSessionId,
        after_sequence: i64,
    ) -> bool {
        if self.timeline.session_id.as_ref() == Some(session_id) {
            return self.timeline_has_older
                && self
                    .timeline
                    .items
                    .first()
                    .is_some_and(|item| item.sequence > after_sequence);
        }
        self.session_views
            .get(session_id.as_str())
            .is_some_and(|view| {
                view.timeline.session_id.as_ref() == Some(session_id)
                    && view.timeline_has_older
                    && view
                        .timeline
                        .items
                        .first()
                        .is_some_and(|item| item.sequence > after_sequence)
            })
    }

    pub(in crate::app) fn optimistic_user_message_for_row(
        &self,
        row: &TimelineRow,
    ) -> Option<&OptimisticUserMessage> {
        let session_id = self
            .active_timeline()
            .session_id
            .as_ref()
            .or(self.child_agent_render_session.as_ref())
            .or(self.view_session_id.as_ref())
            .or(self.selected_session_id.as_ref())?;
        let rows = self.optimistic_user_messages.get(session_id.as_str())?;
        rows.iter().find(|message| {
            row.item_ids
                .iter()
                .any(|item_id| item_id == message.item_id.as_str())
        })
    }

    /// Every unsent row the borrowed view still projects, oldest first.
    pub(in crate::app) fn pending_optimistic_user_messages(&self) -> Vec<&OptimisticUserMessage> {
        let Some(session_id) = self
            .timeline
            .session_id
            .as_ref()
            .or(self.view_session_id.as_ref())
        else {
            return Vec::new();
        };
        let Some(rows) = self.optimistic_user_messages.get(session_id.as_str()) else {
            return Vec::new();
        };
        unconfirmed_optimistic_rows(rows, &self.timeline)
    }

    /// The unsent row that speaks for one durable submission, if it is still
    /// held.
    pub(in crate::app) fn optimistic_user_message_for_submission(
        &self,
        session_id: &VibexSessionId,
        message_idempotency_key: &str,
    ) -> Option<&OptimisticUserMessage> {
        self.optimistic_user_messages
            .get(session_id.as_str())?
            .iter()
            .find(|row| row.message_idempotency_key.as_deref() == Some(message_idempotency_key))
    }

    /// Projects a pre-dispatch durable submission from another client (e.g.
    /// mobile, TUI, IM) using the same optimistic user row, prompt-derived
    /// title, and running posture as a locally initiated new session.
    ///
    /// Submissions this workbench already installed locally are skipped so
    /// local failed-send retry/recovery state remains untouched. Queued
    /// follow-up turns arriving while an earlier turn is still executing or
    /// pending on the same session are also skipped until they become the
    /// active head turn.
    pub(in crate::app) fn apply_remote_pending_message_submission(
        &mut self,
        pending: vibex_core::PendingMessageSubmission,
    ) -> bool {
        if self
            .optimistic_user_message_for_submission(
                &pending.session_id,
                &pending.message_idempotency_key,
            )
            .is_some()
        {
            return false;
        }
        let session_id = pending.session_id.clone();
        if self
            .registered_session(session_id.as_str())
            .is_some_and(|session| session.state == AgentSessionState::Running)
            || self.session_turn_pending(&session_id)
            || self
                .remote_pending_submission_keys
                .values()
                .any(|existing_session_id| existing_session_id == &session_id)
        {
            return false;
        }
        let session_key = session_id.as_str().to_string();
        let key = pending.message_idempotency_key.clone();
        let candidate = OptimisticUserMessage {
            session_id: session_id.clone(),
            message_idempotency_key: Some(key.clone()),
            item_id: TimelineItemId::new(),
            after_sequence: pending.after_sequence,
            submitted_at_ms: pending.submitted_at_ms,
            text: pending.text,
            attachments: pending.attachments,
            mentions: pending.mentions,
            provenance: pending.provenance,
        };
        if self.session_view_has_paginated_past(&session_id, pending.after_sequence)
            || self
                .session_view_timeline(&session_id)
                .is_some_and(|timeline| {
                    !confirmed_optimistic_rows(&[&candidate], timeline).is_empty()
                })
        {
            return false;
        }
        let prompt_title =
            session_title_from_first_message(&candidate.text, &candidate.attachments);
        self.remote_pending_submission_keys
            .insert(key, session_id.clone());
        self.install_optimistic_user_message(candidate);
        let mut sidebar_changed = false;
        if let Some(title) = prompt_title {
            let needs_title = self.registered_session(&session_key).is_none_or(|session| {
                session.title == agent_session_fallback_title(&session.agent_id)
            });
            if needs_title {
                self.pending_new_session_titles
                    .entry(session_key.clone())
                    .or_insert_with(|| title.clone());
                if let Some(session) = self
                    .sessions
                    .iter_mut()
                    .find(|session| session.id == session_id)
                    && session.title == agent_session_fallback_title(&session.agent_id)
                {
                    session.title = title.clone();
                    sidebar_changed = true;
                }
                if let Some(session) = self.delegated_sessions.get_mut(&session_key)
                    && session.title == agent_session_fallback_title(&session.agent_id)
                {
                    session.title = title;
                    sidebar_changed = true;
                }
            }
        }
        if !self.session_turn_pending(&session_id) {
            self.set_session_turn_pending(&session_id, true);
            sidebar_changed = true;
        }
        if sidebar_changed {
            self.invalidate_sidebar_projection_cache();
            self.reconcile_sidebar_state();
            self.publish_sidebar_invalidation();
        }
        true
    }

    /// Retires the optimistic projection installed for a remote-originated
    /// submission once the authority marks it terminal.
    pub(in crate::app) fn settle_remote_pending_message_submission(
        &mut self,
        session_id: &VibexSessionId,
        message_idempotency_key: &str,
        status: vibex_core::MessageSubmissionStatus,
    ) -> bool {
        if self
            .remote_pending_submission_keys
            .remove(message_idempotency_key)
            .is_none()
        {
            if status == vibex_core::MessageSubmissionStatus::Completed {
                return self
                    .mark_optimistic_user_message_settled(session_id, message_idempotency_key);
            }
            return false;
        }
        let mut changed = self.discard_optimistic_user_message(session_id, message_idempotency_key);
        let has_other_remote_pending = self
            .remote_pending_submission_keys
            .values()
            .any(|id| id == session_id);
        if !has_other_remote_pending {
            let release_pending = match status {
                vibex_core::MessageSubmissionStatus::Completed => self
                    .registered_session(session_id.as_str())
                    .cloned()
                    .is_none_or(|session| {
                        !self.reconcile_pending_agent_turn(&session)
                            && !matches!(
                                session.state,
                                AgentSessionState::Running | AgentSessionState::NeedsInput
                            )
                    }),
                _ => {
                    self.pending_new_session_titles.remove(session_id.as_str());
                    true
                }
            };
            if release_pending && self.session_turn_pending(session_id) {
                self.set_session_turn_pending(session_id, false);
                changed = true;
            }
        }
        changed
    }

    pub(in crate::app) fn apply_runtime_selection_state(
        &mut self,
        session_id: &VibexSessionId,
        state: AgentSessionRuntimeSelectionState,
        cx: &mut Context<Self>,
    ) -> bool {
        let selected = self.selected_session_id.as_ref() == Some(session_id);
        let mut changed = if selected {
            if self.runtime_selection.as_ref() == Some(&state) {
                false
            } else {
                self.runtime_selection = Some(state.clone());
                self.refresh_active_suggestions(ComposerTarget::Session, cx);
                true
            }
        } else if self.session_view_exists(session_id) {
            let changed = self.with_session_view(session_id, |this| {
                let changed = this.runtime_selection.as_ref() != Some(&state);
                this.runtime_selection = Some(state.clone());
                changed
            });
            if changed {
                self.notify_composer_view(Some(session_id), cx);
            }
            changed
        } else {
            false
        };
        // Deferred session creation returns `Initializing` before the initial
        // runtime switch commits and converges SQLite to `Idle` without
        // emitting a separate `SessionUpdated` snapshot. Mirror that
        // convergence once the authoritative runtime selection reports `Ready`
        // with a committed binding so cached snapshots (especially side chats)
        // never stay stuck in `Initializing`.
        if state.status == SessionRuntimeSelectionStatus::Ready
            && state.pending_switch_id.is_none()
            && state.current_binding_id.is_some()
            && state.desired == state.effective
            && let Some(session) = self.registered_session_mut(session_id.as_str())
            && session.state == AgentSessionState::Initializing
        {
            session.state = AgentSessionState::Idle;
            self.invalidate_sidebar_projection_cache();
            changed = true;
        }
        self.reconcile_optimistic_runtime_selection(session_id, &state, cx);
        if selected
            && state.status == SessionRuntimeSelectionStatus::Ready
            && state.actionable_error.is_none()
        {
            self.queue_runtime_config_degradation_notices_once(
                session_id.as_str(),
                &state.desired,
                &state.effective,
            );
        }
        if state.status == SessionRuntimeSelectionStatus::Ready {
            self.maybe_probe_native_steering(session_id, state.activation_generation, cx);
        }
        changed
    }

    /// Probes the session's live runtime for native steering support once per
    /// activation generation. The queue uses the cached answer to decide
    /// whether to expose the native steer action.
    pub(in crate::app) fn maybe_probe_native_steering(
        &mut self,
        session_id: &VibexSessionId,
        activation_generation: i64,
        cx: &mut Context<Self>,
    ) {
        let session_key = session_id.as_str().to_string();
        if self
            .native_steering_probed_generations
            .get(&session_key)
            .is_some_and(|probed| *probed == activation_generation)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.native_steering_probed_generations
            .insert(session_key.clone(), activation_generation);
        self.native_steering_unsupported_session_ids
            .remove(&session_key);
        let authority_generation = self.authority_generation;
        let was_active = self.agent_session_is_active(session_id);
        let probe_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .native_steering_supported(probe_session_id)
                .await
        });
        let callback_session_id = session_id.clone();
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.authority_generation != authority_generation
                        || this.native_steering_probed_generations.get(&session_key)
                            != Some(&activation_generation)
                    {
                        return;
                    }
                    let changed = match outcome {
                        Ok(Ok(true)) => {
                            let supported_changed = this
                                .native_steering_supported_session_ids
                                .insert(session_key.clone());
                            let unsupported_changed = this
                                .native_steering_unsupported_session_ids
                                .remove(&session_key);
                            supported_changed || unsupported_changed
                        }
                        Ok(Ok(false)) => {
                            let supported_changed = this
                                .native_steering_supported_session_ids
                                .remove(&session_key);
                            // A cold idle session without a live ACP attachment
                            // answers `false` before its runtime has started, so
                            // only an active session's negative answer proves
                            // native steering is unsupported.
                            let unsupported_changed = if was_active
                                || this.agent_session_is_active(&callback_session_id)
                            {
                                this.native_steering_unsupported_session_ids
                                    .insert(session_key.clone())
                            } else {
                                false
                            };
                            supported_changed || unsupported_changed
                        }
                        Ok(Err(_)) | Err(_) => this
                            .native_steering_supported_session_ids
                            .remove(&session_key),
                    };
                    if changed {
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn reconcile_optimistic_runtime_selection(
        &mut self,
        session_id: &VibexSessionId,
        state: &AgentSessionRuntimeSelectionState,
        cx: &mut Context<Self>,
    ) {
        // The new-session page seeds the draft's selection so the composer can
        // render while the authority creates the row. That entry is display
        // state, not a change request: turning it into a desired-selection
        // write races the initial runtime switch, which has not committed an
        // effective selection yet. The creation's own projection answers the
        // display once the session acknowledges it.
        if self
            .pending_new_session
            .as_ref()
            .is_some_and(|pending| pending.session_id == *session_id)
        {
            return;
        }
        let Some(desired) = self
            .optimistic_runtime_selections
            .get(session_id.as_str())
            .cloned()
        else {
            return;
        };
        if desired == state.desired
            && !self
                .runtime_selection_requests_in_flight
                .contains(session_id.as_str())
        {
            self.optimistic_runtime_selections
                .remove(session_id.as_str());
            return;
        }
        self.request_pending_runtime_selection(session_id, state, false, cx);
    }

    pub(in crate::app) fn request_pending_runtime_selection(
        &mut self,
        session_id: &VibexSessionId,
        state: &AgentSessionRuntimeSelectionState,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime_selection_requests_in_flight
            .contains(session_id.as_str())
        {
            return;
        }
        let Some(desired) = self
            .optimistic_runtime_selections
            .get(session_id.as_str())
            .cloned()
        else {
            return;
        };
        if !force && desired == state.desired {
            self.optimistic_runtime_selections
                .remove(session_id.as_str());
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };

        let session_key = session_id.as_str().to_string();
        let requested_session_id = session_id.clone();
        let runner_session_id = requested_session_id.clone();
        let requested_desired = desired.clone();
        let expected_revision = state.session_revision;
        let expected_selection_revision = state.selection_revision;
        let preference_epoch = self.runtime_preference_write_fence.begin(&desired.agent_id);
        self.runtime_selection_requests_in_flight
            .insert(session_key.clone());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome = backend
                .agent()
                .set_desired_runtime(MutationRequest::new(SetDesiredAgentSessionRuntimeRequest {
                    session_id: runner_session_id.clone(),
                    idempotency_key: format!("desktop-runtime:{}", unix_timestamp_ms()),
                    expected_revision,
                    expected_selection_revision,
                    desired,
                    interaction: RuntimeSelectionInteraction::Seamless,
                }))
                .await;
            // The native path also re-reads a cached selection state as an
            // error fallback; remote clients re-render from the next
            // authoritative RuntimeSelection event instead.
            (outcome, None)
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let result = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.runtime_selection_requests_in_flight
                        .remove(&session_key);
                    match result {
                        Ok((outcome, observed)) => match outcome {
                            Ok(state) => {
                                let persisted = state.desired.clone();
                                // The authority may resolve the requested
                                // selection to a normalized one (a dropped
                                // reasoning effort, a normalized model id).
                                // Comparing that answer with the raw request
                                // again would fire the same switch forever, so
                                // the normalized selection replaces the
                                // optimistic one.
                                if persisted != requested_desired {
                                    this.optimistic_runtime_selections
                                        .remove(requested_session_id.as_str());
                                    this.queue_runtime_mode_notice(&requested_desired, &persisted);
                                }
                                this.apply_runtime_selection_state(
                                    &requested_session_id,
                                    state,
                                    cx,
                                );
                                this.remember_runtime_selection_if_current(
                                    &persisted,
                                    preference_epoch,
                                );
                            }
                            Err(error) => {
                                if let Some(state) = observed {
                                    this.apply_runtime_selection_state(
                                        &requested_session_id,
                                        state,
                                        cx,
                                    );
                                }
                                let target_is_still_current = this
                                    .optimistic_runtime_selections
                                    .get(requested_session_id.as_str())
                                    == Some(&requested_desired);
                                if target_is_still_current
                                    && matches!(
                                        error.code.as_str(),
                                        "runtime_switch_revision_conflict"
                                            | "desired_selection_revision_conflict"
                                    )
                                    && this.is_side_chat_session_id(requested_session_id.as_str())
                                {
                                    this.fetch_side_chat_runtime_selection(
                                        &requested_session_id,
                                        cx,
                                    );
                                } else if target_is_still_current
                                    && !matches!(
                                        error.code.as_str(),
                                        "runtime_switch_revision_conflict"
                                            | "desired_selection_revision_conflict"
                                    )
                                {
                                    this.optimistic_runtime_selections
                                        .remove(requested_session_id.as_str());
                                    let message = format!("{}: {}", error.code, error.message);
                                    if this.selected_session_id.as_ref()
                                        == Some(&requested_session_id)
                                    {
                                        this.agent_error = Some(message);
                                        this.refresh_active_suggestions(
                                            ComposerTarget::Session,
                                            cx,
                                        );
                                    } else if this.session_view_exists(&requested_session_id) {
                                        this.with_session_view(&requested_session_id, |this| {
                                            this.agent_error = Some(message);
                                        });
                                        this.notify_composer_view(Some(&requested_session_id), cx);
                                    }
                                }
                            }
                        },
                        Err(error) => {
                            if this
                                .optimistic_runtime_selections
                                .get(requested_session_id.as_str())
                                == Some(&requested_desired)
                            {
                                this.optimistic_runtime_selections
                                    .remove(requested_session_id.as_str());
                                let message = format!("runtime switch failed: {error}");
                                if this.selected_session_id.as_ref() == Some(&requested_session_id)
                                {
                                    this.agent_error = Some(message);
                                    this.refresh_active_suggestions(ComposerTarget::Session, cx);
                                } else if this.session_view_exists(&requested_session_id) {
                                    this.with_session_view(&requested_session_id, |this| {
                                        this.agent_error = Some(message);
                                    });
                                    this.notify_composer_view(Some(&requested_session_id), cx);
                                }
                            }
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn selected_agent_session_state(&self) -> Option<AgentSessionState> {
        let state = if self.agent_turn_pending {
            Some(AgentSessionState::Running)
        } else {
            self.selected_session().map(|session| session.state)
        };
        timeline_session_state_for_render(
            self.selected_session_id.as_ref(),
            self.timeline.session_id.as_ref(),
            self.agent_loading,
            state,
        )
    }

    /// The lifecycle state of the session whose view is live.
    ///
    /// A session group pane renders another session's parked view while the
    /// selection still names the focused pane, so the conversation projection
    /// must read the view's session. When the focused pane is the one rendering
    /// the two are the same session and this matches
    /// [`Self::selected_agent_session_state`].
    pub(in crate::app) fn live_agent_session_state(&self) -> Option<AgentSessionState> {
        let timeline_session_id = self.timeline.session_id.clone();
        let turn_pending = self.live_turn_pending();
        let state = if turn_pending {
            Some(AgentSessionState::Running)
        } else {
            timeline_session_id
                .as_ref()
                .and_then(|session_id| self.registered_session(session_id.as_str()))
                .map(|session| session.state)
        };
        timeline_session_state_for_render(
            timeline_session_id.as_ref(),
            self.timeline.session_id.as_ref(),
            self.agent_loading,
            state,
        )
    }

    /// Whether the live view's session has an Agent turn in flight.
    /// Whether the borrowed view's session has a turn in flight.
    ///
    /// A row's `streaming` flag says "this row is the unfinished tail of a
    /// turn"; it stays set when a turn was interrupted, because nothing ever
    /// finalizes those items. Anything that *animates* while a row streams has
    /// to ask the session instead: an interrupted turn left a repeating shimmer
    /// running in every pane holding that session, which kept the whole
    /// workbench repainting at frame rate with no work in flight.
    pub(in crate::app) fn borrowed_session_turn_is_live(&self) -> bool {
        agent_turn_is_active(self.live_turn_pending(), self.live_agent_session_state())
    }

    pub(in crate::app) fn live_turn_pending(&self) -> bool {
        self.timeline
            .session_id
            .as_ref()
            .map_or(self.agent_turn_pending, |session_id| {
                self.session_turn_pending(session_id)
            })
    }

    /// The view's turns, with each Claude subagent's rows under its card.
    pub(in crate::app) fn conversation_turns(&self) -> Vec<TimelineConversationTurn> {
        let mut turns = self.conversation_turns_flat();
        turns.iter_mut().for_each(nest_subagent_rows);
        turns
    }

    pub(in crate::app) fn conversation_turns_flat(&self) -> Vec<TimelineConversationTurn> {
        if let Some(items) = self
            .pending_user_message_edit
            .as_ref()
            .and_then(|edit| edit.projected_items(&self.timeline))
        {
            return timeline_conversation_turns_with_leading_turn_start(
                &items,
                Some(AgentSessionState::Running),
                true,
                self.ui_state.session.reasoning_display_mode,
                self.timeline.leading_turn_start,
            );
        }
        if let Some(items) = timeline_with_optimistic_user_messages(
            &self.timeline,
            &self.optimistic_user_messages,
            self.view_session_id.as_ref(),
        ) {
            return timeline_conversation_turns_with_leading_turn_start(
                &items,
                self.live_agent_session_state(),
                self.live_turn_pending(),
                self.ui_state.session.reasoning_display_mode,
                self.timeline.leading_turn_start,
            );
        }
        self.timeline.conversation_turns_with_reasoning_mode(
            self.live_agent_session_state(),
            self.live_turn_pending(),
            self.ui_state.session.reasoning_display_mode,
        )
    }

    pub(in crate::app) fn current_conversation_turns_cache_key(&self) -> ConversationTurnsCacheKey {
        ConversationTurnsCacheKey {
            session_id: self.timeline.session_id.clone(),
            timeline_revision: self.timeline.revision,
            item_count: self.timeline.items.len(),
            end_sequence: self.timeline.authoritative_end_sequence,
            session_state: self.live_agent_session_state(),
            agent_turn_pending: self.live_turn_pending(),
            pending_edit: self
                .pending_user_message_edit
                .as_ref()
                .map(PendingUserMessageEdit::cache_key),
            optimistic_messages: self
                .pending_optimistic_user_messages()
                .iter()
                .map(|message| message.cache_key())
                .collect(),
            reasoning_display_mode: self.ui_state.session.reasoning_display_mode,
            leading_turn_start: self.timeline.leading_turn_start,
        }
    }

    pub(in crate::app) fn sync_conversation_turns_render_cache(&self) {
        *self.conversation_turns_render_cache.borrow_mut() = self.conversation_turns_cache.clone();
    }

    pub(in crate::app) fn conversation_turns_cached(
        &mut self,
    ) -> Rc<Vec<Rc<TimelineConversationTurn>>> {
        let key = self.current_conversation_turns_cache_key();
        if self.view.conversation_turns_cache_key.as_ref() != Some(&key) {
            let previous_key = self.view.conversation_turns_cache_key.clone();
            let incrementally_refreshed = previous_key.as_ref().is_some_and(|previous_key| {
                refresh_conversation_turns_cache_incrementally(
                    &mut self.view.conversation_turns_cache,
                    previous_key,
                    &key,
                    &self.view.timeline,
                )
            });
            if !incrementally_refreshed {
                self.conversation_turns_cache =
                    Rc::new(self.conversation_turns().into_iter().map(Rc::new).collect());
            }
            let turns = self.conversation_turns_cache.as_slice();
            self.conversation_turns_summary = ConversationTurnsSummary::from_turns_after_leading(
                turns,
                self.timeline_starts_mid_turn,
            );
            self.conversation_turns_cache_key = Some(key);
            // The projection just moved, so every memoized render fingerprint
            // describes a turn shape that no longer exists.
            self.timeline_turn_layout_signature_cache.clear();
            // The unit walk is keyed on the turn's shape rather than on its row
            // revisions, and each unit carries a row's `last_sequence` as the
            // revision the run resolves its measurement by. A re-projection can
            // advance those sequences without moving any count the shape key
            // sees, so drop the walk here as well.
            self.timeline_process_units_cache.clear();
            self.rebuild_session_turn_usage_map();
            self.sync_conversation_turns_render_cache();
        }
        self.conversation_turns_cache.clone()
    }

    pub(in crate::app) fn select_session(
        &mut self,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        // Side-chat sessions belong to their parent main chat and always open
        // in the right-side editor panel rather than replacing the main pane.
        if self.is_side_chat_session_id(session_id.as_str()) {
            self.open_existing_side_chat_from_reference(session_id, cx);
            return;
        }
        if self.ui_state.bot_sidebar.enabled
            && !self.bot_shell.bot_mode
            && let Some(bot_id) = self.bot_for_session(&session_id).map(|b| b.id.clone())
        {
            let is_direct_topic = self
                .bot_shell
                .bots
                .iter()
                .find(|b| b.id == bot_id)
                .and_then(|b| b.home_session_id.as_ref())
                == Some(&session_id)
                || self
                    .bot_shell
                    .home_sessions_by_bot
                    .get(&bot_id)
                    .is_some_and(|topics| topics.iter().any(|t| t.session_id == session_id));
            if is_direct_topic {
                self.select_bot_space_topic(bot_id, session_id, cx);
            } else {
                self.select_bot_by_id(bot_id, cx);
            }
            return;
        }
        if self.bot_shell.bot_mode && !self.is_bot_session(&session_id) {
            self.bot_shell.bot_mode = false;
            self.bot_shell.nsh_subview = None;
            self.bot_shell.nsh_file_preview = None;
            self.bot_shell.nsh_idle_review_open = false;
            self.pause_bot_nsh_host();
        }
        self.dismiss_sidebar_for_navigation();
        let active_id = self.runtime_registry.active_runtime_id().to_string();
        self.sync_sidebar_tab_to_runtime(&active_id);
        // Selecting a delegated session from anywhere — a result, search, a
        // pane, a notification — reveals it in the ownership tree. A branch the
        // user closed stays closed until they open it, but a branch that only
        // happens to be closed because it was never touched must not hide the
        // session that was just asked for.
        self.reveal_delegated_session(session_id.as_str(), cx);
        let primary_tab_changed = self.ui_state.workbench.active_tab != "agent";
        if primary_tab_changed {
            self.sync_current_navigation_entry();
            self.usage_session_filter = None;
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.sync_activity_rail_stage_auto_collapse(false);
            self.queue_ui_state();
        }
        self.select_session_with_history(session_id.clone(), !primary_tab_changed, cx);
        if primary_tab_changed {
            self.push_current_navigation_entry();
        }
        // Clicking the row of the terminal session that is already open does
        // not navigate anywhere, so the activity sync never sees a change. The
        // click still put the keyboard on the row; ask the page to take it
        // back.
        if self
            .registered_session(session_id.as_str())
            .is_some_and(AgentSession::is_terminal)
        {
            self.session_terminal_focus_request = Some(session_id.as_str().to_string());
        }
        cx.notify();
    }

    /// Selects the session named by a clicked system notification. The
    /// notification tag carries the session id, so a click returns the user to
    /// the agent that raised it. Unknown ids (for example a session closed
    /// after the notification was posted) are ignored.
    pub(crate) fn focus_session_from_notification(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Ok(session_id) = VibexSessionId::parse(session_id) else {
            return;
        };
        if self.registered_session(session_id.as_str()).is_some() {
            self.select_session(session_id, cx);
            self.pending_sidebar_locate_selected = true;
            cx.notify();
            return;
        }
        let active_id = self.runtime_registry.active_runtime_id();
        let candidate_runtime = std::iter::once(LOCAL_RUNTIME_ID)
            .chain(
                self.runtime_registry
                    .runtimes
                    .iter()
                    .map(|rt| rt.id.as_str()),
            )
            .filter(|rt_id| *rt_id != active_id)
            .find(|rt_id| {
                self.sidebar_mirrors.get(rt_id).is_some_and(|mirror| {
                    mirror
                        .sessions
                        .iter()
                        .any(|candidate| candidate.id == session_id)
                })
            })
            .map(str::to_string);
        if let Some(target_rt) = candidate_runtime {
            self.select_scoped_session_with_options(target_rt, session_id, true, true, cx);
        }
    }

    pub(in crate::app) fn clear_child_agent_context(&mut self) {
        self.child_agent_timelines.clear();
        self.child_agent_markdown_states.clear();
        let retired = self.child_agent_thumbnail_cache.clear();
        self.retire_render_images(retired);
        self.child_agent_timeline_scrollers.clear();
        self.child_agent_timeline_scroller_revisions.clear();
        self.child_agent_expanded_delegations.clear();
        self.child_agent_tabs.clear();
        self.child_agent_active_tab = None;
        if self.child_agent_panel_active || self.computer_panel_active || self.phone_panel.active {
            self.child_agent_panel_active = false;
            self.computer_panel_active = false;
            self.drop_embedded_phone_panel(true);
            self.ui_state.workbench.right_rail_visible = false;
            self.right_rail_overlay_open = false;
        }
    }

    pub(in crate::app) fn select_session_with_history(
        &mut self,
        session_id: VibexSessionId,
        record_history: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_side_chat_session_id(session_id.as_str()) {
            self.open_existing_side_chat_from_reference(session_id, cx);
            return;
        }
        // The draft of the session being left is saved before anything swaps its
        // view out. Switching to the session that is already shown keeps it
        // too, which is harmless: the store then holds exactly what the
        // textarea does.
        self.remember_composer_draft(cx);
        // Only a real navigation ends the sidebar's multi-selection. The
        // authoritative list is re-read on every sidebar invalidation and
        // answers with the session that is already open, so clearing here
        // unconditionally tore the selection apart once every refresh — the
        // rows the reader had just picked survived only until the next
        // snapshot arrived. A plain click still collapses the selection to its
        // own row in `update_sidebar_move_selection`, which is the affordance
        // that owns that gesture, and a navigation to another session drops it
        // as before.
        let navigation_changed = self.selected_session_id.as_ref() != Some(&session_id);
        if navigation_changed {
            self.clear_sidebar_move_selection();
        }
        self.home_arena.update(cx, |arena, cx| arena.close(cx));
        let was_new_session_open = self.new_session_open;
        self.new_session_open = false;
        self.new_session_right_rail_open = false;
        self.new_session_preview_open = false;
        self.new_session_error = None;
        self.set_code_side_chat_supported(true, cx);
        if was_new_session_open {
            if self.preview_fullscreen_active {
                self.code_workbench
                    .update(cx, |workbench, cx| workbench.exit_fullscreen(cx));
            }
            let entering_pending_new_session = self
                .pending_new_session
                .as_ref()
                .is_some_and(|pending| pending.session_id == session_id);
            if !entering_pending_new_session {
                self.plugin_slots.deactivate_right_rail(cx);
            }
        }
        self.sync_agent_streaming_surface_visibility();
        if self.mark_project_session_read_and_sync(&session_id, cx) {
            self.publish_sidebar_invalidation();
        }
        let runtime = self.local_authority();
        if runtime.is_none() && self.backend.is_none() {
            return;
        }
        if navigation_changed {
            // The inline goal editor belongs to the session it was opened on.
            self.composer_plan.goal_editing = false;
            // So does the schedule popover: its target is a session id, and
            // carrying the open flag across would open the next session's clock.
            self.message_schedule_open = None;
            self.message_schedule_editor = None;
            self.clear_prompt_drafts_popover_without_window();
        }
        let runtime_initializing = self
            .registered_session(session_id.as_str())
            .is_some_and(|session| session.state == AgentSessionState::Initializing);
        if record_history && navigation_changed {
            self.sync_current_navigation_entry();
        }
        let state_owner = self
            .registered_session(session_id.as_str())
            .map(|session| self.workspace_state_owner(session));
        let owner_unchanged = self.workspace_layout_owner == state_owner;
        if let Some(owner) = state_owner.clone() {
            self.switch_workspace_layout_owner(Some(owner), cx);
        }
        if was_new_session_open && owner_unchanged {
            let restored_mode = right_rail_mode_from_activity_id(
                self.ui_state.right_rail.selected_activity_id.as_deref(),
            );
            if self.right_rail_mode != restored_mode {
                self.right_rail_mode = restored_mode;
                self.code_workbench.update(cx, |workbench, cx| {
                    workbench.right_rail_mode = restored_mode;
                    cx.notify();
                });
                self.code_right_rail
                    .update(cx, |right_rail, cx| right_rail.set_mode(restored_mode, cx));
            }
            self.right_rail_overlay_open = !self.last_visibility.right_rail_docked
                && self.ui_state.workbench.right_rail_visible;
            self.preview_overlay_open =
                !self.last_visibility.preview_docked && self.ui_state.workbench.preview_visible;
        }
        if let (Some(backend), Some(session)) = (
            self.backend.clone(),
            self.registered_session(session_id.as_str()).cloned(),
        ) {
            self.ui_state.workbench.selected_workspace_id =
                Some(session.workspace_id.as_str().to_string());
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_workspace(
                    backend,
                    session.workspace_id,
                    std::path::PathBuf::from(session.workspace_root),
                    state_owner,
                    cx,
                )
            });
        }
        if !navigation_changed
            && (self.is_bot_stage_open()
                || !should_defer_timeline_streaming_work(
                    &self.ui_state.workbench.active_tab,
                    self.new_session_open,
                ))
        {
            self.refresh_deferred_child_agent_timelines(cx);
        }
        let timeline_load_in_flight = self.view_session_id.as_ref() == Some(&session_id)
            && (self.timeline_load_updates.upgrade().is_some()
                || self.session_group_view_loads.contains(session_id.as_str()));
        if self.selected_session_id.as_ref() == Some(&session_id)
            && ((self.timeline.session_id.as_ref() == Some(&session_id)
                && ((!self.agent_loading && !self.timeline.needs_authoritative_refetch)
                    || timeline_load_in_flight))
                || (self.timeline.session_id.is_none() && timeline_load_in_flight))
        {
            return;
        }
        if navigation_changed && let Some(edit) = self.inline_user_message_edit.take() {
            self.invalidate_timeline_turn_measurement(&edit.turn_id);
            self.rebuild_timeline_sizes();
        }
        if navigation_changed {
            // Child tabs and expanded previews are scoped to the parent
            // session currently shown in the center timeline. Do not leave a
            // previous parent's child session visible after navigation.
            self.clear_child_agent_context();
            self.selection_menu.close(motion::reduced_motion(cx));
            self.notify_selection_translation_overlay(cx);
            self.ui_surface_inline_loading.clear();
            let keep_side_chat_id = self.side_chat_session_id_for(session_id.as_str());
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_inline_ui_surface_browsers_for_session(&session_id, cx);
                workbench.close_other_side_chat_tabs(keep_side_chat_id.as_deref(), cx);
            });
        }
        self.session_generation = self.session_generation.saturating_add(1);
        // Cancel any history-paging rail jump on the outgoing session view;
        // each session view retains its own turn index and preview text cache.
        self.pending_rail_turn_jump = None;
        let generation = self.session_generation;
        let previous_session_id = self.selected_session_id.clone();
        self.selected_session_id = Some(session_id.clone());
        self.sync_session_group_focus(&session_id);
        // Selecting a session borrows the view that session already owns. The
        // view keeps its timeline, its scroll position and its expansion state,
        // so switching back is instant and cannot show another session's
        // conversation. A session that was never opened gets a fresh view here
        // and is loaded below.
        let had_view = self.borrow_session_view(&session_id);
        let had_loaded_view = had_view && !self.agent_loading;
        if navigation_changed {
            // Release cached thumbnail GPU textures and full-resolution preview
            // assets for any parked session that is no longer visibly pinned on
            // screen so RSS drops back cleanly after leaving an image-heavy session.
            self.release_inactive_session_view_image_resources(cx);
        }
        self.sync_management_pairing_context(cx);
        self.queue_agent_ui_state();
        if record_history && navigation_changed {
            self.push_current_navigation_entry();
        }
        self.agent_turn_pending = self.session_turn_pending(&session_id);
        self.agent_error = None;
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_bottom_control.visible = false;
        self.timeline_bottom_control.mounted = false;
        self.timeline_bottom_control.close_task = None;
        self.timeline_duration_tick_task = None;
        self.timeline_scrollbar_interaction_active = false;
        self.composer_terminals.clear();
        self.selected_composer_terminal_id = None;
        self.composer_terminal_mode = false;
        self.composer_terminal_panel_open = false;
        self.composer_terminal_panel_mounted = false;
        self.composer_terminal_panel_close_task = None;
        self.composer_terminal_expanded = false;
        self.composer_terminal_resize_drag = None;
        self.composer_terminal_dragging = false;
        self.composer_terminal_drop_target = None;
        self.composer_terminal_pane_drop_target = None;
        self.composer_terminal_split.clear();
        self.pending_composer_terminal_pane_id = None;
        self.composer_terminal_surfaces.clear();
        self.active_composer_terminal_surface_ids.clear();
        if had_loaded_view {
            self.agent_loading = false;
            self.refresh_borrowed_view_geometry();
        } else if !self.pending_optimistic_user_messages().is_empty() {
            self.agent_loading = false;
            self.invalidate_timeline_render_caches();
            self.rebuild_timeline_sizes();
        } else {
            self.agent_loading = true;
        }
        self.refresh_agent_token_usage(&session_id, cx);
        self.refresh_session_turn_token_usage(&session_id, cx);
        // A borrowed view already holds settled history. When clean, patch
        // above its end sequence; when parked while the session ran, keep every
        // settled turn before the live turn and re-read from that turn's user
        // message so the view never collapses to a cold window and pages back
        // in.
        let resume = self.timeline_resume_plan_for_session(&session_id, had_loaded_view);
        if navigation_changed {
            self.clear_suggestions();
        } else {
            match self
                .composer_suggestions
                .context
                .as_ref()
                .map(|context| context.target)
            {
                Some(ComposerTarget::Session) => {
                    self.refresh_active_suggestions(ComposerTarget::Session, cx)
                }
                Some(ComposerTarget::NewSession) => self.clear_suggestions(),
                None => {}
            }
        }
        if self
            .pending_new_session
            .as_ref()
            .is_some_and(|pending| pending.session_id == session_id)
        {
            self.agent_loading = false;
            return;
        }
        let workspace_id = self
            .registered_session(session_id.as_str())
            .map(|session| session.workspace_id.clone());
        // The read patches this view's tail, or re-opens the newest window when
        // the tail grew past what patching is worth. Re-opening drops the rows
        // the view was holding, so it is asked to keep the turn the borrowed
        // view's anchor names — the same rule a refetch follows. A view that
        // was following the bottom has no anchor and reads the window alone.
        self.capture_timeline_scroll_anchor();
        let cover_sequence = combine_timeline_cover_sequence(
            self.timeline_follow
                .anchor_span
                .map(|span| span.first_sequence),
            self.loaded_timeline_cover_sequence_for_session(Some(&session_id)),
        );
        if let Some(runtime) = runtime.clone() {
            self.load_agent_session_timeline(
                runtime.clone(),
                session_id.clone(),
                workspace_id.clone(),
                generation,
                TimelineWindowRead::resuming(resume).covering(cover_sequence),
                cx,
            );
            if let Some(backend) = self.backend.clone() {
                self.load_agent_session_terminals(
                    backend,
                    session_id.clone(),
                    workspace_id,
                    generation,
                    cx,
                );
            }
            if runtime_initializing {
                self.agent_projection_task = None;
                self.runtime_heartbeat_task = None;
                self.load_agent_session_projection(
                    runtime.clone(),
                    session_id.clone(),
                    generation,
                    cx,
                );
                if let Some(previous_session_id) = previous_session_id
                    && previous_session_id != session_id
                {
                    let runtime_client_id = self.runtime_client_id.clone();
                    gpui_tokio::Tokio::spawn(cx, async move {
                        runtime
                            .agent()
                            .runtime_lifecycle()
                            .detach_runtime(
                                DetachRuntimeRequest {
                                    session_id: previous_session_id,
                                    client_id: runtime_client_id,
                                },
                                "desktop",
                            )
                            .await
                    })
                    .detach();
                }
            } else {
                self.load_agent_session_projection(
                    runtime.clone(),
                    session_id.clone(),
                    generation,
                    cx,
                );
                self.start_runtime_heartbeat(
                    runtime,
                    previous_session_id,
                    session_id,
                    generation,
                    cx,
                );
            }
        } else {
            // Remote-client mode: the authoritative timeline arrives over the
            // backend RPC; terminals, the projection cache, and the heartbeat
            // are authority-local concerns.
            self.load_agent_session_timeline_remote(
                session_id.clone(),
                generation,
                TimelineWindowRead::resuming(resume).covering(cover_sequence),
                cx,
            );
            self.load_agent_session_projection_remote(session_id, generation, cx);
        }
    }

    /// Remote twin of [`Self::load_agent_session_timeline`]: pages the
    /// authoritative timeline through the backend and applies the same
    /// replacement bookkeeping the native loader performs.
    /// `window` says how the read may answer, and carries the prefix a resumed
    /// view already holds.
    pub(in crate::app) fn load_agent_session_timeline_remote(
        &mut self,
        session_id: VibexSessionId,
        generation: u64,
        window: TimelineWindowRead,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request_session_id = session_id.clone();
        let updates = self.begin_timeline_load();
        let state = self.live_agent_session_state();
        let pending = self.live_turn_pending();
        let reasoning = self.ui_state.session.reasoning_display_mode;
        // The read describes the revision the session is at when it is asked
        // for, not whichever revision it reaches while it runs; see the native
        // twin for why the request-time revision is the one that may be cached.
        let load_revision = self
            .registered_session(session_id.as_str())
            .map(|session| session.updated_at_ms);
        let TimelineWindowRead {
            resume,
            contiguous,
            cover_sequence,
            anchor_recovery_spent,
        } = window;
        // A resumed load keeps the prefix the view already holds, so its leading
        // end — and whether that end sits inside a turn — is whatever the view
        // had. Only the window a read fetches can move it.
        let resumed_starts_mid_turn = self.timeline_starts_mid_turn;
        let resumed_leading_turn_start = self.timeline.leading_turn_start;
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (
                items,
                timeline_has_older,
                timeline_omitted,
                timeline_starts_mid_turn,
                leading_turn_start,
            ) = match resume {
                Some(resume) => {
                    match fetch_timeline_tail_via_backend(
                        backend.clone(),
                        request_session_id.clone(),
                        resume.after_sequence,
                        resume.max_items,
                        resume.verify_first,
                    )
                    .await?
                    {
                        Some(tail) => (
                            resume.prefix.into_iter().chain(tail).collect(),
                            resume.timeline_has_older,
                            None,
                            resumed_starts_mid_turn,
                            resumed_leading_turn_start,
                        ),
                        None => {
                            let page = fetch_timeline_window_or_contiguous_via_backend(
                                backend,
                                request_session_id.clone(),
                                contiguous,
                                cover_sequence,
                            )
                            .await?;
                            let starts_mid_turn = !page.starts_at_turn_start;
                            let leading_turn_start = page.leading_turn_start;
                            (
                                page.items,
                                page.has_older,
                                page.omitted,
                                starts_mid_turn,
                                leading_turn_start,
                            )
                        }
                    }
                }
                None => {
                    let page = fetch_timeline_window_or_contiguous_via_backend(
                        backend,
                        request_session_id.clone(),
                        contiguous,
                        cover_sequence,
                    )
                    .await?;
                    let starts_mid_turn = !page.starts_at_turn_start;
                    let leading_turn_start = page.leading_turn_start;
                    (
                        page.items,
                        page.has_older,
                        page.omitted,
                        starts_mid_turn,
                        leading_turn_start,
                    )
                }
            };
            PreparedTimeline::prepare_with_older_in(
                request_session_id,
                items,
                timeline_has_older,
                timeline_starts_mid_turn,
                leading_turn_start,
                timeline_omitted,
                state,
                pending,
                reasoning,
                clipboard_bucket,
            )
            .await
        });
        self.agent_load_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_generation != generation
                        || this.selected_session_id.as_ref() != Some(&session_id)
                    {
                        return;
                    }
                    this.agent_loading = false;
                    this.timeline_load_updates = Default::default();
                    match outcome {
                        Ok(Ok(prepared)) => {
                            clear_stale_remote_timeout_agent_error(&mut this.agent_error);
                            let install = if anchor_recovery_spent {
                                this.install_prepared_timeline_covering(
                                    prepared,
                                    &mut updates.borrow_mut(),
                                )
                            } else {
                                this.install_prepared_timeline(prepared, &mut updates.borrow_mut())
                            };
                            match install {
                                TimelineInstall::Installed => {}
                                TimelineInstall::AnchorLost => {
                                    // The window opens below the turn the
                                    // reader is holding. Keep the borrowed view
                                    // on screen and re-read once with the anchor
                                    // covered; that answer installs regardless.
                                    this.reread_timeline_covering_reader_anchor(cx);
                                    return;
                                }
                                TimelineInstall::Stale | TimelineInstall::Omitted => {
                                    this.refresh_selected_agent_timeline(cx);
                                    return;
                                }
                            }
                            if this.timeline.needs_authoritative_refetch {
                                this.refresh_selected_agent_timeline(cx);
                            }
                            // A paired authority reconciles the turn outcome
                            // from its own fresh read exactly like the native
                            // loader, so an enabled session opened onto a
                            // failed turn starts its countdown here instead of
                            // waiting for a probe that this load just replaced.
                            // The cache owns the reconciliation: it retires the
                            // probe only for a verdict, because this page may
                            // end mid-turn and the probe is then the only reader
                            // left that can judge the revision.
                            if let Some(session_updated_at_ms) = load_revision {
                                let ended_normally =
                                    authoritative_loaded_turn_status(&this.timeline.items);
                                this.cache_auto_continue_turn_status(
                                    &session_id,
                                    session_updated_at_ms,
                                    ended_normally,
                                    cx,
                                );
                            }
                            if this.is_bot_stage_open()
                                || !should_defer_timeline_streaming_work(
                                    &this.ui_state.workbench.active_tab,
                                    this.new_session_open,
                                )
                            {
                                this.rebuild_timeline_sizes();
                            }
                            if this.timeline_follow.following_bottom {
                                this.request_timeline_scroll_to_latest();
                            } else {
                                this.timeline_scroll_anchor_pending = true;
                            }
                        }
                        Ok(Err(error)) => {
                            let message = format!("{}: {}", error.code, error.message);
                            if this.active_bot_direct_session_id().as_ref() == Some(&session_id) {
                                this.bot_shell.set_action_error(message.clone());
                            }
                            this.agent_error = Some(message);
                        }
                        Err(error) => {
                            let message = format!("Agent action failed: {error}");
                            if this.active_bot_direct_session_id().as_ref() == Some(&session_id) {
                                this.bot_shell.set_action_error(message.clone());
                            }
                            this.agent_error = Some(message);
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    /// `window` says how the read may answer, and carries the prefix a resumed
    /// view already holds.
    pub(in crate::app) fn load_agent_session_timeline(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        session_id: VibexSessionId,
        workspace_id: Option<vibex_core::WorkspaceId>,
        generation: u64,
        window: TimelineWindowRead,
        cx: &mut Context<Self>,
    ) {
        let poll_runtime = runtime.clone();
        let request_session_id = session_id.clone();
        let updates = self.begin_timeline_load();
        let state = self.live_agent_session_state();
        let pending = self.live_turn_pending();
        let reasoning = self.ui_state.session.reasoning_display_mode;
        // The window this read returns describes the revision the session is at
        // when the read is asked for, not whichever revision it reaches while
        // the read runs. Carrying the request-time revision is what keeps a
        // turn that ends mid-read from being judged by the previous turn's
        // tail: a superseded answer is refused, and the completion probe
        // answers for the revision that is actually current.
        let load_revision = self
            .registered_session(session_id.as_str())
            .map(|session| session.updated_at_ms);
        let TimelineWindowRead {
            resume,
            contiguous,
            cover_sequence,
            anchor_recovery_spent,
        } = window;
        // A resumed load keeps the prefix the view already holds, so its leading
        // end — and whether that end sits inside a turn — is whatever the view
        // had. Only the window a read fetches can move it.
        let resumed_starts_mid_turn = self.timeline_starts_mid_turn;
        let resumed_leading_turn_start = self.timeline.leading_turn_start;
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (
                items,
                timeline_has_older,
                timeline_omitted,
                timeline_starts_mid_turn,
                leading_turn_start,
            ) = match resume {
                Some(resume) => {
                    match fetch_timeline_tail(
                        runtime.clone(),
                        request_session_id.clone(),
                        resume.after_sequence,
                        resume.max_items,
                        resume.verify_first,
                    )
                    .await?
                    {
                        Some(tail) => (
                            resume.prefix.into_iter().chain(tail).collect(),
                            resume.timeline_has_older,
                            None,
                            resumed_starts_mid_turn,
                            resumed_leading_turn_start,
                        ),
                        // Nothing above the prefix is worth patching, so open
                        // the session again rather than replay the history
                        // between where the view stopped and where it is.
                        None => {
                            let page = fetch_timeline_window_or_contiguous(
                                runtime,
                                request_session_id.clone(),
                                contiguous,
                                cover_sequence,
                            )
                            .await?;
                            let starts_mid_turn = !page.starts_at_turn_start;
                            let leading_turn_start = page.leading_turn_start;
                            (
                                page.items,
                                page.has_older,
                                page.omitted,
                                starts_mid_turn,
                                leading_turn_start,
                            )
                        }
                    }
                }
                None => {
                    let page = fetch_timeline_window_or_contiguous(
                        runtime,
                        request_session_id.clone(),
                        contiguous,
                        cover_sequence,
                    )
                    .await?;
                    let starts_mid_turn = !page.starts_at_turn_start;
                    let leading_turn_start = page.leading_turn_start;
                    (
                        page.items,
                        page.has_older,
                        page.omitted,
                        starts_mid_turn,
                        leading_turn_start,
                    )
                }
            };
            PreparedTimeline::prepare_with_older_in(
                request_session_id,
                items,
                timeline_has_older,
                timeline_starts_mid_turn,
                leading_turn_start,
                timeline_omitted,
                state,
                pending,
                reasoning,
                clipboard_bucket,
            )
            .await
        });
        self.agent_load_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_generation != generation
                        || this.selected_session_id.as_ref() != Some(&session_id)
                    {
                        return;
                    }
                    this.agent_loading = false;
                    this.timeline_load_updates = Default::default();
                    match outcome {
                        Ok(Ok(prepared)) => {
                            let install = if anchor_recovery_spent {
                                this.install_prepared_timeline_covering(
                                    prepared,
                                    &mut updates.borrow_mut(),
                                )
                            } else {
                                this.install_prepared_timeline(prepared, &mut updates.borrow_mut())
                            };
                            match install {
                                TimelineInstall::Installed => {}
                                TimelineInstall::AnchorLost => {
                                    // The window opens below the turn the
                                    // reader is holding. Keep the borrowed view
                                    // on screen and re-read once with the anchor
                                    // covered; that answer installs regardless.
                                    this.reread_timeline_covering_reader_anchor(cx);
                                    return;
                                }
                                TimelineInstall::Stale | TimelineInstall::Omitted => {
                                    this.refresh_selected_agent_timeline(cx);
                                    return;
                                }
                            }
                            if this.timeline.needs_authoritative_refetch {
                                this.refresh_selected_agent_timeline(cx);
                            }
                            // A load attributes its page to the revision it was
                            // asked for. The cache refuses to displace a verdict
                            // with an unjudged reading and retires the probe only
                            // for a verdict, so a page that ends mid-turn can
                            // neither erase an answer nor cancel the reader that
                            // is still going to give one.
                            if let Some(session_updated_at_ms) = load_revision {
                                let ended_normally =
                                    authoritative_loaded_turn_status(&this.timeline.items);
                                this.cache_auto_continue_turn_status(
                                    &session_id,
                                    session_updated_at_ms,
                                    ended_normally,
                                    cx,
                                );
                            }
                            if this.is_bot_stage_open()
                                || !should_defer_timeline_streaming_work(
                                    &this.ui_state.workbench.active_tab,
                                    this.new_session_open,
                                )
                            {
                                this.rebuild_timeline_sizes();
                            }
                            if this.is_bot_stage_open()
                                || !should_defer_timeline_streaming_work(
                                    &this.ui_state.workbench.active_tab,
                                    this.new_session_open,
                                )
                            {
                                this.start_agent_poll(
                                    poll_runtime.clone(),
                                    session_id.clone(),
                                    workspace_id.clone(),
                                    generation,
                                    this.timeline.authoritative_end_sequence.or(Some(0)),
                                    cx,
                                );
                            }
                            let search_jump_applied = this.apply_pending_session_search_jump(cx);
                            if !search_jump_applied {
                                if this.timeline_follow.following_bottom {
                                    this.request_timeline_scroll_to_latest();
                                } else {
                                    this.timeline_scroll_anchor_pending = true;
                                }
                            }
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(format!("session load task failed: {error}"));
                        }
                    }
                    this.finish_startup_loading(cx);
                    cx.notify();
                });
            },
        ));
    }

    /// What the rail and a delegation preview read of one child Agent session.
    ///
    /// Only the half the caller names is projected, and each half is kept with
    /// the content it was folded from: a long subagent run holds tens of
    /// thousands of items, and re-folding them on every frame — for a rail that
    /// often has not moved since the previous one — was the single most
    /// expensive thing a repaint did. See [`ChildAgentProjection`].
    pub(in crate::app) fn child_agent_timeline_snapshot(
        &mut self,
        session_id: &VibexSessionId,
        parts: ChildAgentSnapshotParts,
    ) -> Option<ChildAgentTimelineSnapshot> {
        let reasoning_display_mode = self.ui_state.session.reasoning_display_mode;
        let state = self.child_agent_timelines.get_mut(session_id.as_str())?;
        Some(child_agent_snapshot_from_state(
            state,
            parts,
            reasoning_display_mode,
        ))
    }

    pub(in crate::app) fn ensure_child_agent_timeline(
        &mut self,
        session_id: VibexSessionId,
        force_reload: bool,
        cx: &mut Context<Self>,
    ) {
        let key = session_id.as_str().to_string();
        let load_generation = {
            let state = self
                .child_agent_timelines
                .entry(key.clone())
                .or_insert_with(|| ChildAgentTimelineState::new(session_id.clone()));
            if state.loading
                || (!force_reload && state.loaded && !state.timeline.needs_authoritative_refetch)
            {
                return;
            }
            state.loading = true;
            state.error = None;
            state.load_generation = state.load_generation.wrapping_add(1);
            state.load_generation
        };
        let Some(backend) = self.backend.clone() else {
            if let Some(state) = self.child_agent_timelines.get_mut(&key) {
                state.loading = false;
                state.error = Some("Agent runtime is not available".to_string());
            }
            cx.notify();
            return;
        };
        let request_session_id = session_id.clone();
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome =
                fetch_child_agent_session_snapshot_via_backend(backend, request_session_id).await;
            match (outcome, clipboard_bucket) {
                (Ok((session, mut items)), Some(bucket))
                    if timeline_items_have_data_image_attachment(&items) =>
                {
                    match tokio::task::spawn_blocking(move || {
                        materialize_timeline_items_images(&mut items, Some(&bucket));
                        (session, items)
                    })
                    .await
                    {
                        Ok(result) => Ok(result),
                        Err(error) => Err(vibex_core::VibexError::storage(
                            "timeline_image_materialize_failed",
                            error.to_string(),
                        )),
                    }
                }
                (outcome, _) => outcome,
            }
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let Some(state) = this.child_agent_timelines.get_mut(&key) else {
                        return;
                    };
                    if state.load_generation != load_generation {
                        return;
                    }
                    state.loading = false;
                    match outcome {
                        Ok(Ok((session, items))) => {
                            let fetched_end_sequence = items.last().map(|item| item.sequence);
                            let live_tail = state
                                .timeline
                                .items
                                .iter()
                                .filter(|item| {
                                    fetched_end_sequence
                                        .is_none_or(|sequence| item.sequence > sequence)
                                })
                                .cloned()
                                .collect::<Vec<_>>();
                            state
                                .timeline
                                .replace_authoritative(session_id.clone(), items);
                            state.session = Some(session);
                            for item in live_tail {
                                state.timeline.apply_live(TimelineLiveEvent {
                                    session_id: session_id.clone(),
                                    sequence: item.sequence,
                                    item,
                                });
                            }
                            state.loaded = true;
                            state.error = None;
                        }
                        Ok(Err(error)) => {
                            state.error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            state.error = Some(format!("child session load task failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(in crate::app) fn apply_child_agent_timeline_events(
        &mut self,
        selected_session_id: Option<&VibexSessionId>,
        batches: &BTreeMap<String, Vec<TimelineLiveEvent>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = false;
        let mut reloads = Vec::new();
        for event in batches.values().flatten() {
            if selected_session_id == Some(&event.session_id) {
                continue;
            }
            let Some(state) = self
                .child_agent_timelines
                .get_mut(event.session_id.as_str())
            else {
                continue;
            };
            changed |= state.timeline.apply_live(event.clone());
            if state.timeline.needs_authoritative_refetch && !state.loading {
                reloads.push(event.session_id.clone());
            }
        }
        reloads.sort();
        reloads.dedup();
        for session_id in reloads {
            self.ensure_child_agent_timeline(session_id, true, cx);
        }
        changed
    }

    pub(in crate::app) fn defer_child_agent_timeline_events(
        &mut self,
        events: &[TimelineLiveEvent],
    ) {
        for event in events {
            if !timeline_live_event_is_well_formed(event) {
                continue;
            }
            if let Some(state) = self
                .child_agent_timelines
                .get_mut(event.session_id.as_str())
            {
                state.timeline.mark_lagged();
            }
        }
    }

    pub(in crate::app) fn refresh_deferred_child_agent_timelines(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let reloads = self
            .child_agent_timelines
            .values()
            .filter(|state| state.timeline.needs_authoritative_refetch && !state.loading)
            .filter_map(|state| state.timeline.session_id.clone())
            .collect::<Vec<_>>();
        for session_id in reloads {
            self.ensure_child_agent_timeline(session_id, true, cx);
        }
    }

    pub(in crate::app) fn toggle_child_agent_delegation(
        &mut self,
        delegation: &TimelineDelegationProjection,
        cx: &mut Context<Self>,
    ) {
        let delegation_id = delegation.delegation_id.as_str().to_string();
        if !self.child_agent_expanded_delegations.remove(&delegation_id) {
            self.child_agent_expanded_delegations.insert(delegation_id);
            self.ensure_child_agent_timeline(delegation.child_session_id.clone(), false, cx);
        }
        cx.notify();
    }

    /// Re-reads the selected session once after a prepared window was refused
    /// for dropping the reader's anchored turn.
    ///
    /// The refused window never became the projection, so the borrowed view
    /// still paints the conversation the reader left. The re-read is contiguous
    /// and covers the anchor's oldest sequence; it is marked as the one recovery
    /// read, so its answer installs even when the place still cannot be kept —
    /// a failed page under load must not turn the refusal into a retry loop.
    pub(in crate::app) fn reread_timeline_covering_reader_anchor(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.capture_timeline_scroll_anchor();
        let cover_sequence = combine_timeline_cover_sequence(
            self.timeline_follow
                .anchor_span
                .map(|span| span.first_sequence),
            self.loaded_timeline_cover_sequence_for_session(Some(&session_id)),
        );
        let generation = self.session_generation;
        let window = TimelineWindowRead::contiguous()
            .covering(cover_sequence)
            .anchor_recovery_spent();
        if let Some(runtime) = self.local_authority() {
            let workspace_id = self
                .registered_session(session_id.as_str())
                .map(|session| session.workspace_id.clone());
            self.load_agent_session_timeline(
                runtime,
                session_id,
                workspace_id,
                generation,
                window,
                cx,
            );
        } else {
            self.load_agent_session_timeline_remote(session_id, generation, window, cx);
        }
    }

    /// Builds a tail-resume plan for a borrowed session view when it is safe
    /// to preserve its loaded prefix.
    ///
    /// A clean view resumes above `authoritative_end_sequence`. A view that was
    /// parked while its session kept running (or observed a live-stream gap at
    /// or after `timeline_live_gap_sequence`) still holds every settled turn
    /// strictly before that boundary verbatim; only the trailing live turn (or
    /// any unfinished turn at or after the gap) may have mutated in place,
    /// missed live events, or compacted in the store. Re-reading from that
    /// turn's user message and verifying that row's sequence and id preserves
    /// all earlier loaded turns without collapsing the transcript to a short
    /// cold window.
    pub(in crate::app) fn timeline_resume_plan_for_session(
        &self,
        session_id: &VibexSessionId,
        had_view: bool,
    ) -> Option<TimelineResume> {
        if !had_view
            || self.timeline.session_id.as_ref() != Some(session_id)
            || self.pending_user_message_edit.is_some()
        {
            return None;
        }
        if !self.timeline.needs_authoritative_refetch {
            let after_sequence = self.timeline.authoritative_end_sequence.unwrap_or(0);
            return (after_sequence > 0).then(|| TimelineResume {
                prefix: self.timeline.items.clone(),
                after_sequence,
                timeline_has_older: self.timeline_has_older,
                verify_first: None,
                max_items: AGENT_TIMELINE_RESUME_MAX_ITEMS,
            });
        }
        let earliest_active_sequence = timeline_earliest_active_sequence(&self.timeline.items);
        let max_boundary_sequence =
            match (earliest_active_sequence, self.timeline_live_gap_sequence) {
                (Some(active), Some(gap)) => Some(active.min(gap)),
                (active, gap) => active.or(gap),
            };
        let boundary_index = self
            .timeline
            .items
            .iter()
            .enumerate()
            .rev()
            .find(|(_, item)| {
                item.kind == vibex_core::TimelineItemKind::UserMessage
                    && max_boundary_sequence.is_none_or(|limit| item.sequence <= limit)
            })
            .map(|(index, _)| index)?;
        let boundary = &self.timeline.items[boundary_index];
        if boundary.sequence <= 0 {
            return None;
        }
        let after_sequence = boundary.sequence.saturating_sub(1);
        let dropped_tail_items = self.timeline.items.len().saturating_sub(boundary_index);
        Some(TimelineResume {
            prefix: self.timeline.items[..boundary_index].to_vec(),
            after_sequence,
            timeline_has_older: self.timeline_has_older,
            verify_first: Some((boundary.sequence, boundary.id.clone())),
            max_items: AGENT_TIMELINE_RESUME_MAX_ITEMS.saturating_add(dropped_tail_items),
        })
    }

    /// Oldest sequence already loaded in the borrowed view for `session_id`, so
    /// an authoritative replacement while following the bottom does not drop
    /// already-loaded history and trigger an upward jump + page-by-page reload.
    pub(in crate::app) fn loaded_timeline_cover_sequence_for_session(
        &self,
        session_id: Option<&VibexSessionId>,
    ) -> Option<i64> {
        let session_id = session_id?;
        (self.timeline.session_id.as_ref() == Some(session_id))
            .then(|| self.timeline.items.first().map(|item| item.sequence))
            .flatten()
    }

    pub(in crate::app) fn refresh_selected_agent_timeline(&mut self, cx: &mut Context<Self>) {
        if self.timeline_load_updates.upgrade().is_some() {
            // The in-flight full read also repairs gaps. Repeated stream
            // batches must not cancel it before it can install the prefix.
            self.timeline.mark_lagged();
            return;
        }
        // A replacement opens the newest window, which is not where a reader who
        // scrolled up is. Record their place now — before the read, because the
        // install cannot describe a position the new window has already dropped
        // — and ask the read to reach back far enough to keep the turn it names.
        // Without this, a lagged refetch during a stream put the reader back at
        // the bottom: the anchor resolved to nothing, the old offset survived,
        // and the list clamped it to the newest row.
        self.capture_timeline_scroll_anchor();
        let cover_sequence = combine_timeline_cover_sequence(
            self.timeline_follow
                .anchor_span
                .map(|span| span.first_sequence),
            self.loaded_timeline_cover_sequence_for_session(self.selected_session_id.as_ref()),
        );
        let (runtime, session_id) = (self.local_authority(), self.selected_session_id.clone());
        let (Some(runtime), Some(session_id)) = (runtime, session_id) else {
            if let Some(session_id) = self.selected_session_id.clone() {
                self.timeline.mark_lagged();
                let resume = self.timeline_resume_plan_for_session(&session_id, true);
                let generation = self.session_generation;
                // This is the recovery read: a window that skipped stored rows
                // is refused and lands here, so it must not be answered with
                // the same banded window again. When a verified turn-boundary
                // resume plan is available, patch from that turn instead of
                // dropping already-loaded settled history.
                let window = TimelineWindowRead::contiguous().covering(cover_sequence);
                self.load_agent_session_timeline_remote(
                    session_id,
                    generation,
                    window.with_resume(resume),
                    cx,
                );
            }
            return;
        };
        let workspace_id = self
            .registered_session(session_id.as_str())
            .map(|session| session.workspace_id.clone());
        self.timeline.mark_lagged();
        let resume = self.timeline_resume_plan_for_session(&session_id, true);
        let window = TimelineWindowRead::contiguous().covering(cover_sequence);
        self.load_agent_session_timeline(
            runtime,
            session_id,
            workspace_id,
            self.session_generation,
            window.with_resume(resume),
            cx,
        );
    }

    pub(in crate::app) fn load_agent_session_projection(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        session_id: VibexSessionId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let request_session_id = session_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            runtime
                .agent()
                .runtime_selection()
                .get_selection_state(&request_session_id)
        });
        self.agent_projection_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_generation != generation
                        || this.selected_session_id.as_ref() != Some(&session_id)
                    {
                        return;
                    }
                    match outcome {
                        Ok(Ok(selection)) => {
                            this.runtime_selection_uninitialized_sessions
                                .remove(session_id.as_str());
                            this.cloned_preferred_runtime_selections
                                .remove(session_id.as_str());
                            this.apply_runtime_selection_state(&session_id, selection, cx);
                        }
                        Ok(Err(error))
                            if error.code == "session_runtime_selection_uninitialized" =>
                        {
                            // Imported and cloned sessions predate live runtime
                            // selection state; the composer offers initialization
                            // instead of surfacing this as an error.
                            if let Some(hint) =
                                session_clone::extract_cloned_preferred_runtime_selection_from_vibex_error(
                                    &error,
                                )
                            {
                                this.cloned_preferred_runtime_selections
                                    .insert(session_id.as_str().to_string(), hint);
                            }
                            this.runtime_selection_uninitialized_sessions
                                .insert(session_id.as_str().to_string());
                            this.runtime_selection = None;
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error =
                                Some(format!("session projection task failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(in crate::app) fn load_agent_session_terminals(
        &mut self,
        backend: BackendFacade,
        session_id: VibexSessionId,
        workspace_id: Option<vibex_core::WorkspaceId>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(workspace_id) = workspace_id.as_ref() {
                backend
                    .terminal()
                    .list_terminals(workspace_id.clone())
                    .await
                    .map(running_terminal_sessions)
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        });
        self.agent_terminal_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.session_generation != generation
                        || this.selected_session_id.as_ref() != Some(&session_id)
                    {
                        return;
                    }
                    let dirty = match outcome {
                        Ok(terminals) => this.sync_terminal_sessions(terminals, cx),
                        Err(error) => {
                            this.runtime_note_error =
                                Some(format!("session terminal task failed: {error}"));
                            true
                        }
                    };
                    if dirty {
                        cx.notify();
                    }
                });
            },
        ));
    }

    pub(in crate::app) fn start_runtime_heartbeat(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        previous_session_id: Option<VibexSessionId>,
        session_id: VibexSessionId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let client_id = self.runtime_client_id.clone();
        let heartbeat_ms = runtime.polling_policy().attach_heartbeat_ms;
        let heartbeat_session_id = session_id.clone();
        let (warning_tx, mut warning_rx) = mpsc::unbounded_channel();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(previous_session_id) = previous_session_id
                && previous_session_id != heartbeat_session_id
            {
                let _ = runtime
                    .agent()
                    .runtime_lifecycle()
                    .detach_runtime(
                        DetachRuntimeRequest {
                            session_id: previous_session_id,
                            client_id: client_id.clone(),
                        },
                        "desktop",
                    )
                    .await;
            }
            loop {
                let warning = runtime_attachment_warning(
                    runtime
                        .agent()
                        .runtime_lifecycle()
                        .attach_runtime(
                            AttachRuntimeRequest {
                                session_id: heartbeat_session_id.clone(),
                                client_id: client_id.clone(),
                                // Selecting history is read-only. A Viewer lease keeps an
                                // existing runtime warm without spawning one; message and
                                // command dispatch materialize the runtime when work begins.
                                role: RuntimeLeaseRole::Viewer,
                            },
                            "desktop",
                        )
                        .await,
                );
                if let Some(warning) = warning {
                    let _ = warning_tx.send(warning);
                }
                tokio::time::sleep(Duration::from_millis(heartbeat_ms)).await;
            }
        });
        self.runtime_heartbeat_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(warning) = warning_rx.recv().await {
                    let active = entity
                        .update(cx, |this, cx| {
                            if this.session_generation != generation
                                || this.selected_session_id.as_ref() != Some(&session_id)
                            {
                                return false;
                            }
                            this.runtime_note = Some(format!(
                                "Session runtime attachment needs recovery ({warning})"
                            ));
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !active {
                        break;
                    }
                }
                drop(runner);
            },
        ));
    }

    pub(in crate::app) fn start_agent_poll(
        &mut self,
        runtime: Arc<DesktopRuntime>,
        session_id: VibexSessionId,
        workspace_id: Option<vibex_core::WorkspaceId>,
        generation: u64,
        after_sequence: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let policy = runtime.polling_policy();
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel();
        let poll_session_id = session_id.clone();
        let runner_session_id = poll_session_id.clone();
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut after_sequence = after_sequence;
            let mut idle_poll_count = 0_u16;
            let mut last_runtime_poll = Instant::now();
            let mut last_terminal_poll = Instant::now();
            loop {
                // The live event stream is what keeps an active window current;
                // this poll is the fallback for a missing or lagged stream. A
                // window nobody is looking at has no use for either, so it
                // drops to the slow cadence and skips the reads entirely — the
                // next tick after the window returns catches up from
                // `after_sequence`.
                let window_inactive = motion::window_is_inactive();
                let interval = if window_inactive {
                    Duration::from_millis(AGENT_TIMELINE_INACTIVE_POLL_MS)
                } else {
                    agent_timeline_poll_interval(policy.timeline_fallback_ms, idle_poll_count)
                };
                tokio::time::sleep(interval).await;
                if window_inactive {
                    continue;
                }
                let mut received_items = false;
                if let Ok(mut page) = runtime
                    .agent()
                    .fetch_timeline(FetchTimelineRequest {
                        session_id: session_id.clone(),
                        after_sequence,
                        before_sequence: None,
                        limit: 500,
                        max_turns: None,
                        max_bytes: None,
                    })
                    .await
                {
                    after_sequence = page.end_sequence.or(after_sequence);
                    if !page.items.is_empty() {
                        if let Some(bucket) = clipboard_bucket.as_ref()
                            && timeline_items_have_data_image_attachment(&page.items)
                        {
                            let bucket = bucket.clone();
                            let mut items = std::mem::take(&mut page.items);
                            page.items = tokio::task::spawn_blocking(move || {
                                materialize_timeline_items_images(&mut items, Some(&bucket));
                                items
                            })
                            .await
                            .unwrap_or_default();
                        }
                        received_items = true;
                        let _ = signal_tx.send(AgentPollSignal::Timeline(page));
                        if let Ok(session) =
                            runtime.agent().manager().get_session(&session_id).await
                        {
                            let _ = signal_tx.send(AgentPollSignal::Session(session));
                        }
                    }
                }
                idle_poll_count = if received_items {
                    0
                } else {
                    idle_poll_count.saturating_add(1)
                };
                let now = Instant::now();
                if now.duration_since(last_runtime_poll)
                    >= Duration::from_millis(policy.runtime_events_ms)
                {
                    last_runtime_poll = now;
                    if let Ok(state) = runtime
                        .agent()
                        .runtime_selection()
                        .get_selection_state(&session_id)
                    {
                        let _ = signal_tx.send(AgentPollSignal::RuntimeSelection(Box::new(state)));
                    }
                    if let Ok(usage) = runtime_token_usage_snapshot(&runtime, &session_id) {
                        let _ = signal_tx.send(AgentPollSignal::RuntimeUsage {
                            session_id: runner_session_id.clone(),
                            usage,
                        });
                    }
                }
                if now.duration_since(last_terminal_poll)
                    >= Duration::from_millis(policy.terminal_list_ms)
                    && let Some(workspace_id) = workspace_id.as_ref()
                    && let Ok(terminals) = runtime.list_terminals(workspace_id)
                {
                    last_terminal_poll = now;
                    let _ = signal_tx.send(AgentPollSignal::Terminals(running_terminal_sessions(
                        terminals,
                    )));
                }
            }
        });
        self.agent_poll_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(signal) = signal_rx.recv().await {
                    let active = entity
                        .update(cx, |this, cx| {
                            if this.session_generation != generation {
                                return false;
                            }
                            let repaint = match signal {
                                AgentPollSignal::Timeline(page) => this.apply_live_timeline_batch(
                                    page.items
                                        .into_iter()
                                        .map(|item| TimelineLiveEvent {
                                            session_id: page.session_id.clone(),
                                            sequence: item.sequence,
                                            item,
                                        })
                                        .collect(),
                                    cx,
                                ),
                                AgentPollSignal::Session(session) => {
                                    let previous_session =
                                        this.registered_session(session.id.as_str());
                                    let sidebar_changed = session_snapshot_sidebar_changed(
                                        previous_session,
                                        &session,
                                    );
                                    let selected_projection_changed = this
                                        .selected_session_id
                                        .as_ref()
                                        .is_some_and(|selected| selected == &session.id)
                                        && previous_session
                                            .is_none_or(|existing| existing.state != session.state);
                                    let bot_topic_changed =
                                        this.bot_shell.sync_home_session_snapshot(&session);
                                    let changed = this
                                        .registered_session(session.id.as_str())
                                        .is_none_or(|existing| existing != &session);
                                    if changed {
                                        let session_id = session.id.clone();
                                        this.upsert_session_snapshot(session);
                                        if sidebar_changed {
                                            this.reconcile_sidebar_state();
                                            this.publish_sidebar_invalidation();
                                        }
                                        if selected_projection_changed {
                                            this.sync_auto_continue_for_session(&session_id, cx);
                                        }
                                    }
                                    if selected_projection_changed
                                        && (this.is_bot_stage_open()
                                            || !should_defer_timeline_streaming_work(
                                                &this.ui_state.workbench.active_tab,
                                                this.new_session_open,
                                            ))
                                    {
                                        this.refresh_last_timeline_size();
                                    }
                                    RuntimeUiRepaint::from_bool(
                                        (this.is_bot_stage_open()
                                            && (changed || bot_topic_changed))
                                            || (this.is_bot_sidebar_active() && bot_topic_changed)
                                            || session_update_should_repaint(
                                                &this.ui_state.workbench.active_tab,
                                                this.new_session_open,
                                                changed,
                                                sidebar_changed,
                                            ),
                                    )
                                }
                                AgentPollSignal::RuntimeSelection(state) => {
                                    let changed = this.apply_runtime_selection_state(
                                        &poll_session_id,
                                        *state,
                                        cx,
                                    );
                                    RuntimeUiRepaint::from_bool(agent_projection_should_repaint(
                                        &this.ui_state.workbench.active_tab,
                                        changed,
                                    ))
                                }
                                AgentPollSignal::RuntimeUsage { session_id, usage } => {
                                    let changed = if this.selected_session_id.as_ref()
                                        != Some(&session_id)
                                        || this.token_usage == usage
                                    {
                                        false
                                    } else {
                                        this.token_usage = usage;
                                        true
                                    };
                                    RuntimeUiRepaint::from_bool(agent_projection_should_repaint(
                                        &this.ui_state.workbench.active_tab,
                                        changed,
                                    ))
                                }
                                AgentPollSignal::Terminals(terminals) => {
                                    let changed = this.sync_terminal_sessions(terminals, cx);
                                    RuntimeUiRepaint::from_bool(agent_projection_should_repaint(
                                        &this.ui_state.workbench.active_tab,
                                        changed,
                                    ))
                                }
                            };
                            this.apply_runtime_ui_repaint(repaint, cx);
                            true
                        })
                        .unwrap_or(false);
                    if !active {
                        break;
                    }
                }
                drop(runner);
            },
        ));
    }

    pub(in crate::app) fn apply_live_timeline_batch(
        &mut self,
        events: Vec<TimelineLiveEvent>,
        cx: &mut Context<Self>,
    ) -> RuntimeUiRepaint {
        let defer_streaming_work = !self.is_bot_stage_open()
            && !self.session_popouts.has_any()
            && should_defer_timeline_streaming_work(
                &self.ui_state.workbench.active_tab,
                self.new_session_open,
            );
        let mut sidebar_changed = false;
        for event in &events {
            if timeline_live_event_updates_sidebar_timestamp(event)
                && let Some(session) = self.registered_session_mut(event.session_id.as_str())
                && event.item.timestamp_ms > session.last_message_at_ms
            {
                session.last_message_at_ms = event.item.timestamp_ms;
                let immediate_boundary = matches!(
                    &event.item.payload,
                    TimelinePayload::UserMessage(_)
                        | TimelinePayload::AgentMessage(_)
                        | TimelinePayload::Error(_)
                        | TimelinePayload::PermissionRequest(_)
                        | TimelinePayload::ElicitationRequest(_)
                );
                let session_key = event.session_id.as_str();
                let last_repaint = self
                    .sidebar_last_timestamp_repaint_ms
                    .get(session_key)
                    .copied()
                    .unwrap_or(0);
                if immediate_boundary
                    || event.item.timestamp_ms.saturating_sub(last_repaint) >= 1_000
                {
                    self.sidebar_last_timestamp_repaint_ms
                        .insert(session_key.to_string(), event.item.timestamp_ms);
                    sidebar_changed = true;
                }
            }
        }
        if sidebar_changed {
            self.invalidate_sidebar_projection_cache();
        }
        // Every live event is output of some kind — a token, a tool call, a
        // terminal line — so this is the clock the composer's stall notice
        // reads. It runs before the "surface is hidden" return below on purpose:
        // a session that is not on screen is still watched, and its notice is
        // right when the reader comes back to it.
        {
            // One batch streams many chunks of the same session; the clock only
            // needs one visit per session, and `registered_session` is a scan.
            let mut touched = BTreeSet::new();
            for event in &events {
                touched.insert(event.session_id.as_str());
            }
            for session_key in touched {
                self.note_turn_activity(session_key);
            }
        }
        // Keep Projects and Bots unread state completely independent: Bot
        // replies increment Bot/Room unread badges on the `Bots` tab instead of
        // polluting Projects unread completion dots.
        let project_events: Vec<TimelineLiveEvent> = events
            .iter()
            .filter(|event| {
                !self.is_bot_session(&event.session_id)
                    && !self.is_side_chat_currently_visible(event.session_id.as_str())
            })
            .cloned()
            .collect();
        let active_project_session_id = self.actively_viewed_project_session_id().cloned();
        let previous_unread_ids = self
            .remote_client
            .is_some()
            .then(|| self.unread_agent_completion_session_ids.clone());
        let project_unread_changed = update_unread_agent_completions(
            &mut self.unread_agent_completion_session_ids,
            &mut self.unread_agent_message_counts,
            &mut self.unread_completion_watermarks,
            active_project_session_id.as_ref(),
            &project_events,
        );
        if project_unread_changed && let Some(previous) = previous_unread_ids {
            let newly_unread = self.collect_unsynced_remote_unread_additions(&previous);
            self.sync_remote_sessions_unread(newly_unread, true, cx);
        }
        let bot_unread_changed = self.update_unread_bot_replies(&events);
        let bot_permission_changed = events.iter().any(|event| {
            timeline_live_event_is_well_formed(event)
                && matches!(
                    event.item.payload,
                    TimelinePayload::PermissionRequest(_)
                        | TimelinePayload::PermissionResolution(_)
                )
                && self.is_bot_permission_session(&event.session_id)
        });
        if bot_permission_changed {
            self.schedule_bot_event_refresh(false, cx);
        }
        let unread_changed = project_unread_changed || bot_unread_changed;
        // The pending-request index feeds the sidebar rows directly, so it only
        // needs a repaint and an invalidation broadcast, not a projection
        // rebuild.
        let pending_requests_changed =
            update_pending_user_requests(&mut self.pending_user_request_ids, &events);
        if pending_requests_changed {
            sidebar_changed = true;
        }
        // Only broadcast remote sidebar invalidation when unread state or
        // pending user requests change; periodic 1s streaming timestamp
        // repaints are local UI cosmetics and must not fan out remote
        // `CatalogChangeKind::Sidebar` invalidations while turns stream.
        if unread_changed || pending_requests_changed {
            self.publish_sidebar_invalidation();
        }
        // Advance progressive live theme authoring as soon as AI work begins on
        // the authored theme session (leaving the pre-send skin untouched until
        // actual AI activity arrives).
        self.on_live_theme_authoring_timeline_events(&events, cx);
        // Group the batch by session. Every session on screen owns its own view,
        // so the batch has to be routed per session instead of being filtered
        // down to whichever one the sidebar selected: that filter is what used
        // to freeze every non-focused pane while its session kept working.
        let mut batches = BTreeMap::<String, Vec<TimelineLiveEvent>>::new();
        for event in events {
            batches
                .entry(event.session_id.as_str().to_string())
                .or_default()
                .push(event);
        }
        for batch in batches.values() {
            self.notify_for_timeline_events(batch, cx);
        }
        let selected_session_id = self.selected_session_id.clone();
        if defer_streaming_work {
            // The authoritative timelines are deliberately left untouched while
            // the Agent surface is hidden. Reconcile every affected view once
            // the surface is visible again instead of projecting each chunk.
            for (key, batch) in &batches {
                if !batch.iter().any(timeline_live_event_is_well_formed) {
                    continue;
                }
                if selected_session_id
                    .as_ref()
                    .is_some_and(|selected| selected.as_str() == key)
                {
                    self.timeline.mark_lagged();
                } else if let Some(view) = self.session_views.get_mut(key) {
                    view.timeline.mark_lagged();
                }
            }
            self.defer_child_agent_timeline_events(
                &batches
                    .values()
                    .flat_map(|batch| batch.iter().cloned())
                    .collect::<Vec<_>>(),
            );
            let mut repaint = timeline_batch_repaint(
                &self.ui_state.workbench.active_tab,
                unread_changed,
                sidebar_changed,
                false,
                false,
                false,
            );
            if bot_unread_changed {
                repaint.dirty = true;
                repaint.sidebar = true;
            }
            return repaint;
        }
        let child_timeline_changed =
            self.apply_child_agent_timeline_events(selected_session_id.as_ref(), &batches, cx);
        let mut timeline_changed = false;
        let mut timeline_surface_only = true;
        let mut refetch_pending = false;
        // Folding a batch into a view is real work — it re-projects rows and
        // re-measures — and the view store holds many sessions. Only the
        // sessions somebody is looking at are worth it; the rest record that
        // they fell behind and are refetched when they are selected again.
        let visible = self.pinned_session_view_ids();
        for (key, batch) in batches {
            let Ok(session_id) = VibexSessionId::parse(&key) else {
                continue;
            };
            if !self.session_view_exists(&session_id) {
                // Nothing on screen shows this session; the sidebar bookkeeping
                // above is all it needs — except for an enabled auto-continue
                // session, whose turn boundary this batch is the only notice of
                // when the authority publishes no new session revision for it.
                // The sync reads cached state and probes on a backoff, so an
                // ordinary chunk costs a couple of map lookups.
                if self.auto_continue_enabled(&session_id) {
                    self.sync_auto_continue_for_session(&session_id, cx);
                }
                continue;
            }
            if !visible.contains(session_id.as_str()) {
                if let Some(view) = self.session_views.get_mut(session_id.as_str()) {
                    view.timeline.mark_lagged();
                }
                continue;
            }
            // The swap is unweighed: weighing a view walks its whole timeline
            // and every derived projection, and this path runs once per batch
            // per streaming session. The render pass weighs the view when it
            // hands it back, which is where the budget is enforced.
            if !self.borrow_session_view_unweighed(&session_id) {
                // The view was never loaded, so there is nothing to apply the
                // events to. The group loader owns bringing it up.
                self.release_session_view_unweighed();
                continue;
            }
            // The answer that lands while its session is on screen is the one
            // the reader is watching arrive; the view is borrowed here, so this
            // is the one place its rows can be kept open by that fact.
            let watched_final_answer = selected_session_id.as_ref() == Some(&session_id)
                && batch.iter().any(|event| {
                    timeline_live_event_is_well_formed(event)
                        && matches!(
                            &event.item.payload,
                            TimelinePayload::AgentMessage(message) if message.is_final
                        )
                });
            let remote_workspace_mutated = self.remote_client.is_some()
                && selected_session_id.as_ref() == Some(&session_id)
                && batch.iter().any(|event| {
                    timeline_live_event_is_well_formed(event)
                        && (matches!(
                            &event.item.payload,
                            TimelinePayload::AgentMessage(message) if message.is_final
                        ) || matches!(
                            &event.item.payload,
                            TimelinePayload::ToolCall(tool)
                                if matches!(
                                    tool.status,
                                    vibex_core::ToolCallStatus::Completed
                                        | vibex_core::ToolCallStatus::Failed
                                )
                        ))
                });
            let (changed, needs_refetch, batch_surface_only) =
                self.apply_timeline_events_to_borrowed_view(&session_id, batch, cx);
            if watched_final_answer {
                self.keep_watched_turn_answer_open();
            }
            if remote_workspace_mutated {
                self.code_workbench.update(cx, |workbench, cx| {
                    workbench.on_remote_workspace_changed(cx)
                });
            }
            self.release_session_view_unweighed();
            if changed {
                timeline_changed = true;
                timeline_surface_only &= batch_surface_only && !watched_final_answer;
            }
            if needs_refetch {
                refetch_pending = true;
                timeline_surface_only = false;
                self.refresh_session_view_timeline(&session_id, cx);
            }
        }
        // Embedded NSH Bot Space renders from `VibexWorkbench::render` ->
        // `ensure_bot_nsh_host`, so streaming timeline updates in Bot stage (or
        // unread updates while the Bot sidebar is visible behind a stage page)
        // must request a shell repaint to push updates into the NSH bridge.
        if (self.is_bot_stage_open() && (timeline_changed || refetch_pending || bot_unread_changed))
            || (self.is_bot_sidebar_active() && bot_unread_changed)
        {
            return RuntimeUiRepaint::shell();
        }
        if self.session_popouts.has_bot_popouts()
            && (timeline_changed || refetch_pending || bot_unread_changed)
        {
            self.session_popouts.notify_bot_host_views(cx);
        }
        let mut repaint = timeline_batch_repaint_narrowed(
            &self.ui_state.workbench.active_tab,
            unread_changed,
            sidebar_changed,
            child_timeline_changed,
            timeline_changed,
            refetch_pending,
            timeline_changed && timeline_surface_only,
        );
        if bot_unread_changed {
            repaint.dirty = true;
            repaint.sidebar = true;
        }
        repaint
    }

    /// Applies one session's live events to the view currently borrowed.
    ///
    /// The caller has already made `session_id`'s view the borrowed one, so the
    /// ordinary `self.timeline` / `self.conversation_turns_cache` accesses below
    /// operate on that session and no other. Returns whether the projection
    /// changed, whether the view needs an authoritative refetch, and whether a
    /// narrow `TimelineSurfaceView`-only repaint is sufficient.
    pub(in crate::app) fn apply_timeline_events_to_borrowed_view(
        &mut self,
        session_id: &VibexSessionId,
        events: Vec<TimelineLiveEvent>,
        cx: &mut Context<Self>,
    ) -> (bool, bool, bool) {
        debug_assert_eq!(self.timeline.session_id.as_ref(), Some(session_id));
        let before_cache_valid = self.conversation_turns_cache_key.is_some();
        let before_turns_len = self.conversation_turns_cache.len();
        let before_summary = self.conversation_turns_summary;
        let before_unread = self.timeline_follow.unread_count;
        let before_bottom_visible = self.timeline_bottom_control.visible;
        let before_max_offset_positive =
            self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0);
        let before_phase = self
            .conversation_turns_cache
            .last()
            .map(|turn| agent_generation_phase(turn));
        let output_stream_changed = events.iter().any(|event| {
            matches!(
                &event.item.payload,
                TimelinePayload::AgentMessageDelta(_)
                    | TimelinePayload::AgentMessage(_)
                    | TimelinePayload::Reasoning(_)
            )
        });
        let compaction_count_changed = events.iter().any(|event| {
            matches!(
                &event.item.payload,
                TimelinePayload::SystemNotice(notice) if notice.is_context_compaction()
            )
        });
        let updated_ui_surface_ids: Vec<String> = events
            .iter()
            .filter_map(|event| match &event.item.payload {
                TimelinePayload::UiSurface(surface) => Some(surface.surface_id.to_string()),
                TimelinePayload::UiSurfaceAction(action) => Some(action.surface_id.to_string()),
                _ => None,
            })
            .collect();
        let ui_surface_changed = !updated_ui_surface_ids.is_empty();
        if self.selected_session_id.as_ref() == Some(session_id) {
            for event in &events {
                let diagnostic_output: Option<String> = match &event.item.payload {
                    TimelinePayload::Command(command)
                        if command.status != vibex_core::CommandStatus::Started =>
                    {
                        timeline_tool_detail::output(
                            command.raw_extension.as_ref(),
                            command.output_summary.as_deref(),
                            command.exit_code,
                        )
                        .or_else(|| command.output_summary.clone())
                    }
                    TimelinePayload::ToolCall(tool)
                        if matches!(
                            tool.status,
                            vibex_core::ToolCallStatus::Completed
                                | vibex_core::ToolCallStatus::Failed
                        ) =>
                    {
                        tool.output_summary.clone()
                    }
                    _ => None,
                };
                if let Some(output) = diagnostic_output
                    && !output.trim().is_empty()
                {
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.ingest_command_diagnostics(&output, cx);
                    });
                }
            }
        }

        let previous_end_sequence = self.timeline.authoritative_end_sequence;
        let updates_existing_item = previous_end_sequence
            .is_some_and(|end| events.iter().any(|event| event.sequence <= end));
        let text_append_tail = (!updates_existing_item && agent_text_append_batch(&events))
            .then(|| {
                let turns = self.conversation_turns_cached();
                turns.last().map(|turn| (turns.len(), turn.id.clone()))
            })
            .flatten();
        let streaming_updates = (!updates_existing_item)
            .then(|| agent_streaming_delta_updates(&events))
            .flatten();
        // A thought's chunks are folded onto the row the run began at, so a
        // reasoning batch can revise the row the view already holds instead of
        // following it. Only a run the view holds as that one row is replaced
        // in place; a run still spread over several rows is left to the
        // projection, which is what rebuilds a run from its own rows.
        let reasoning_revision = reasoning_revision_replaces_the_run(
            &self.timeline.items,
            previous_end_sequence,
            &events,
        );
        let reasoning_updates = (streaming_updates.is_none()
            && (!updates_existing_item || reasoning_revision))
            .then(|| agent_reasoning_delta_updates(&events))
            .flatten();
        let auto_continue_refresh = timeline_batch_requires_auto_continue_refresh(&events);
        let reasoning_display_mode = self.ui_state.session.reasoning_display_mode;
        let load_updates = self.timeline_load_updates.upgrade();
        if let Some(updates) = load_updates.as_ref() {
            updates.borrow_mut().record(&events, self.timeline.revision);
        }
        let mut expected_end = self.timeline.authoritative_end_sequence;
        let mut batch_gap_sequence: Option<i64> = None;
        for event in &events {
            if self.timeline.session_id.as_ref() != Some(&event.session_id)
                || event.sequence != event.item.sequence
                || event.item.session_id != event.session_id
            {
                continue;
            }
            if let Some(end) = expected_end
                && event.sequence > end.saturating_add(1)
            {
                batch_gap_sequence = Some(batch_gap_sequence.map_or(end, |prev| prev.min(end)));
            }
            expected_end = Some(expected_end.map_or(event.sequence, |end| end.max(event.sequence)));
        }
        if let Some(gap_sequence) = batch_gap_sequence {
            self.timeline_live_gap_sequence = Some(
                self.timeline_live_gap_sequence
                    .map_or(gap_sequence, |existing| existing.min(gap_sequence)),
            );
        }
        let previous_item_count = self.timeline.items.len();
        let changed = self.timeline.apply_live_batch(events);
        if let Some(updates) = load_updates {
            updates.borrow_mut().advance(self.timeline.revision);
        }
        let optimistic_reconciled = changed > 0 && self.reconcile_optimistic_user_message();
        let pending_edit_reconciled = changed > 0 && self.reconcile_pending_user_message_edit();
        let timeline_truncated = self.timeline.items.len() < previous_item_count;
        if changed > 0
            && !ui_surface_changed
            && (!updates_existing_item || reasoning_revision)
            && !timeline_truncated
            && !self.timeline.needs_authoritative_refetch
            && let Some(entry) = self
                .timeline_resolved_ui_surfaces_cache
                .borrow_mut()
                .as_mut()
            && entry.session_id == self.timeline.session_id
        {
            entry.revision = self.timeline.revision;
            entry.item_count = self.timeline.items.len();
        }
        let mut surface_only = false;
        let mut repaint_needed = changed > 0;
        if changed > 0 {
            // A view that still owes an authoritative refetch is not the
            // session's tail — it fell behind the live stream — so its last
            // conversational item cannot judge the current revision. Leaving
            // that revision uncached lets the completion probe answer it from
            // the authority instead.
            if auto_continue_refresh
                && !self.timeline.needs_authoritative_refetch
                && let Some(session_updated_at_ms) = self
                    .registered_session(session_id.as_str())
                    .map(|session| session.updated_at_ms)
            {
                // A live view may only assert the completion it can see: the
                // final answer is the one item that proves the turn ended.
                // Anything else is a view that has not caught up, and the
                // streamed answer arrives as deltas, so the tail it holds is
                // routinely mid-turn while the session has already settled.
                // Caching that reading would pin an "abnormal stop" to the
                // settled revision — a verdict no later event can revise, and
                // the one that keeps a queued auto-send from ever leaving. Such
                // a revision stays uncached so the authority's probe answers it.
                if latest_timeline_turn_ended_normally(&self.timeline.items) == Some(true) {
                    self.cache_auto_continue_turn_status(
                        session_id,
                        session_updated_at_ms,
                        Some(true),
                        cx,
                    );
                }
            }
            let mut streaming_cache_update = None;
            if !self.view.timeline.needs_authoritative_refetch
                && self.view.pending_user_message_edit.is_none()
                && let Some(updates) = streaming_updates.as_deref()
                && let Some(update) = with_detached_conversation_turns_render_cache(
                    &mut self.view.conversation_turns_cache,
                    &self.view.conversation_turns_render_cache,
                    |cache| {
                        append_agent_streaming_deltas_to_cache(
                            cache,
                            &mut self.view.streaming_row_state,
                            updates,
                        )
                    },
                )
            {
                self.conversation_turns_cache_key =
                    Some(self.current_conversation_turns_cache_key());
                streaming_cache_update = Some(update);
            } else if !self.view.timeline.needs_authoritative_refetch
                && self.view.pending_user_message_edit.is_none()
                && let Some(updates) = reasoning_updates.as_deref()
                && let Some(update) = with_detached_conversation_turns_render_cache(
                    &mut self.view.conversation_turns_cache,
                    &self.view.conversation_turns_render_cache,
                    |cache| {
                        append_agent_reasoning_deltas_to_cache(
                            cache,
                            &mut self.view.streaming_row_state,
                            reasoning_display_mode,
                            previous_end_sequence,
                            updates,
                        )
                    },
                )
            {
                self.conversation_turns_cache_key =
                    Some(self.current_conversation_turns_cache_key());
                streaming_cache_update = Some(update);
            } else if updates_existing_item
                || optimistic_reconciled
                || pending_edit_reconciled
                || timeline_truncated
            {
                // A batch this concrete path cannot place — a tool update
                // replacing its own row, an edit, a reconciled optimistic
                // message — is projected from the timeline it arrived in.
                let previous = self.conversation_turns_cache.clone();
                self.conversation_turns_cache_key = None;
                let incoming = self.conversation_turns_cached();
                self.invalidate_changed_timeline_content(&previous, &incoming);
            }
            if let Some(update) = streaming_cache_update.as_ref() {
                self.record_agent_generation_streaming_delta(update);
            } else if output_stream_changed {
                self.invalidate_agent_generation_output_estimate();
            }
            if updates_existing_item || compaction_count_changed {
                self.invalidate_agent_generation_compaction_count();
            }
            if !self.timeline_follow.following_bottom {
                let appended_messages = timeline_agent_message_count_after_sequence(
                    &self.timeline.items,
                    previous_end_sequence,
                );
                self.timeline_follow.content_appended(appended_messages);
            }
            let content_extent_changed = if let Some(update) = streaming_cache_update.as_ref() {
                self.refresh_last_timeline_size_incrementally(update)
            } else if pending_edit_reconciled || timeline_truncated {
                self.rebuild_timeline_sizes()
            } else if let Some((previous_turn_count, previous_turn_id)) = text_append_tail.as_ref()
            {
                self.streaming_row_state = None;
                self.preserve_last_timeline_size_after_text_append(
                    *previous_turn_count,
                    previous_turn_id,
                )
            } else {
                self.refresh_last_timeline_size()
            };
            let should_auto_follow = timeline_should_auto_follow_content(
                self.timeline_follow.following_bottom,
                self.timeline_scroll_wheel_idle_task.is_some(),
                self.timeline_scrollbar_interaction_active,
                content_extent_changed,
            );
            if should_auto_follow {
                self.request_timeline_scroll_to_latest();
            }
            if !updated_ui_surface_ids.is_empty() && !self.timeline_turn_views.is_empty() {
                for surface_id in &updated_ui_surface_ids {
                    self.invalidate_ui_surface_turn_measurement(surface_id);
                }
            }
            let after_turns_len = self.conversation_turns_cache.len();
            let after_summary = self.conversation_turns_summary;
            let after_unread = self.timeline_follow.unread_count;
            let after_max_offset_positive =
                self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0);
            let after_phase = self
                .conversation_turns_cache
                .last()
                .map(|turn| agent_generation_phase(turn));
            surface_only = before_cache_valid
                && self.conversation_turns_cache_key.is_some()
                && streaming_cache_update.is_some()
                && !self.timeline.needs_authoritative_refetch
                && !optimistic_reconciled
                && !pending_edit_reconciled
                && !timeline_truncated
                && !compaction_count_changed
                && !self.timeline_disclosure_animating
                && self.timeline_disclosure_settle_frames == 0
                && self.pending_timeline_reveal_delta == px(0.0)
                && !self.timeline_scroll_anchor_pending
                && before_turns_len > 0
                && after_turns_len == before_turns_len
                && self.timeline_row_sizes.len() == after_turns_len
                && self.timeline_scroll.item_count() == after_turns_len
                && self.timeline_list_synced_turn_ids.len() == after_turns_len
                && after_summary == before_summary
                && after_unread == before_unread
                && after_phase == before_phase
                && after_max_offset_positive == before_max_offset_positive
                && (self.timeline_follow.following_bottom
                    || (after_max_offset_positive == before_bottom_visible));
            if surface_only {
                // Apply any pending bottom-follow scroll before `window.draw`
                // begins so `TimelineSurfaceView::render()` never mutates
                // `timeline_scroll` inside `gpui-fast`'s `try_splice_prepaint`.
                self.apply_pending_timeline_scroll();
            }
            if surface_only
                && reasoning_updates.is_some()
                && reasoning_display_mode == ReasoningDisplayMode::LatestAtBottom
                && !self.bot_shell.bot_mode
                && !content_extent_changed
                && !should_auto_follow
                && let Some(turn) = self.conversation_turns_cache.last().cloned()
                && turn.conclusion_row.is_none()
                && !timeline_turn_finished(&turn)
            {
                let row_id = format!("reasoning-live:{}", turn.id);
                if !self.reasoning_row_open(&row_id)
                    && let Some(body) = turn.live_status.as_deref()
                {
                    let sequence = i64::try_from(self.timeline.revision).unwrap_or(i64::MAX);
                    if timeline_reasoning_summary_preview_unchanged(
                        &mut self.timeline_reasoning_summaries,
                        &row_id,
                        sequence,
                        body,
                        !reasoning_revision,
                        Instant::now(),
                    ) {
                        repaint_needed = false;
                    }
                }
            }
        }
        (
            repaint_needed,
            self.timeline.needs_authoritative_refetch,
            surface_only,
        )
    }

    /// Refetches one session's authoritative timeline, selected or not.
    pub(in crate::app) fn refresh_session_view_timeline(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self.selected_session_id.as_ref() == Some(session_id) {
            self.refresh_selected_agent_timeline(cx);
            return;
        }
        if !self.pinned_session_view_ids().contains(session_id.as_str()) {
            if let Some(view) = self.session_views.get_mut(session_id.as_str()) {
                view.timeline.mark_lagged();
            }
            return;
        }
        self.with_session_view(session_id, |this| this.timeline.mark_lagged());
        self.load_session_group_view(session_id, true, cx);
    }

    /// The name a session's notifications call its Agent by.
    pub(in crate::app) fn session_agent_label(&self, session_id: &str) -> String {
        self.registered_session(session_id)
            .map(|session| runtime_agent_label(&self.agent_snapshots, &session.agent_id))
            .unwrap_or_else(|| "Agent".to_string())
    }

    /// When the session last changed, as far as this workbench has heard.
    pub(in crate::app) fn session_updated_at_ms(&self, session_id: &str) -> Option<i64> {
        self.registered_session(session_id)
            .map(|session| session.updated_at_ms)
    }

    /// Queues an Agent failure that did not arrive as a timeline item.
    ///
    /// It lands on the same per-session card `notify_for_timeline_events` raises
    /// for the failure's error item, so the reports stay one card whichever comes
    /// first. The notification preferences do not gate it: the caller is
    /// answering an action the user just took, not a turn running on its own.
    /// Several of these paths have no `Window`, so the hint waits for the frame
    /// the caller's `cx.notify()` asks for.
    pub(in crate::app) fn queue_agent_failure_hint(
        &mut self,
        session_id: &VibexSessionId,
        detail: String,
        autohide: bool,
    ) {
        if self.is_bot_session(session_id) {
            return;
        }
        let agent_label = self.session_agent_label(session_id.as_str());
        self.pending_agent_failure_hints
            .push(agent_failure_hint(session_id.as_str(), &agent_label, detail).autohide(autohide));
    }

    /// Reports a send that came back with an error.
    ///
    /// A failed turn is already on the timeline and already raises its card, so
    /// writing the composer's error strip as well would report it twice: it joins
    /// the card instead. A send refused before it became a turn left no record
    /// anywhere, so the strip is its only account and keeps the reason readable
    /// until it is dismissed.
    pub(in crate::app) fn report_send_failure(
        &mut self,
        session_id: &VibexSessionId,
        updated_at_ms_before_send: Option<i64>,
        session_after_send: Option<&AgentSession>,
        detail: String,
    ) {
        if !send_failure_ended_a_turn(updated_at_ms_before_send, session_after_send) {
            self.agent_error = Some(detail);
            return;
        }
        // A turn the user interrupted may end in an error, and that is not news
        // to them: the timeline path holds its card back for the same reason.
        if !self
            .notification_suppressed_session_ids
            .contains(session_id.as_str())
        {
            self.queue_agent_failure_hint(session_id, detail, true);
        }
    }

    pub(in crate::app) fn notify_for_timeline_events(
        &mut self,
        events: &[TimelineLiveEvent],
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = events.first().map(|event| event.session_id.as_str()) else {
            return;
        };
        let session_id = session_id.to_string();
        // The same committed item reaches the workbench twice: once over the
        // live event stream and once from the polling fallback. The timeline
        // dedups the second copy, but this path runs before that, so the same
        // high-water mark has to be kept here or one completion raises two
        // identical hints. The mark advances even while notifications are off
        // so re-enabling them cannot replay an already-seen completion.
        let (fresh, watermark) = new_timeline_notification_events(
            events,
            self.notified_timeline_sequences.get(&session_id).copied(),
        );
        if let Some(watermark) = watermark {
            self.notified_timeline_sequences
                .insert(session_id.clone(), watermark);
        }
        // Bot Space is independent from the Projects workbench: Bot replies
        // surface via the unread badge on the `Bots` tab rather than Projects
        // completion/failure hint banners.
        if VibexSessionId::parse(&session_id)
            .ok()
            .is_some_and(|sid| self.is_bot_session(&sid))
        {
            return;
        }
        if fresh.is_empty()
            || !self.ui_state.desktop_behavior.notifications_enabled
            || self
                .notification_suppressed_session_ids
                .contains(&session_id)
        {
            return;
        }
        let agent_label = self.session_agent_label(session_id.as_str());
        let kind = timeline_notification_kind(&fresh, &self.ui_state.desktop_behavior);
        let Some(body) = timeline_notification_body(kind, &agent_label) else {
            return;
        };
        // Route by window focus: an app the user is already looking at gets an
        // in-app hint instead of an OS-level toast, while a backgrounded or
        // minimized app raises a system notification that can reach the user
        // outside the window. Windows Focus Assist (and the macOS/Linux
        // equivalents) still suppress the system notification on their own.
        if let Some(kind) = kind
            && cx.active_window().is_some()
        {
            let failure_detail = timeline_failure_detail(&fresh)
                .filter(|_| matches!(kind, NotificationKind::Failed));
            let hint = match failure_detail {
                Some(detail) => agent_failure_hint(session_id.as_str(), &agent_label, detail),
                None => hint_notification(timeline_notification_tone(kind), body.clone()),
            };
            if self.push_hint_to_mounted_window(hint, false, cx) {
                return;
            }
        }
        // Reusing the session id as the tag makes a newer notification for the
        // same session replace the older one instead of stacking up.
        cx.show_system_notification(SystemNotification {
            tag: SharedString::from(session_id),
            title: SharedString::from("Vibex"),
            body: SharedString::from(body),
            actions: Vec::new(),
        });
    }

    pub(in crate::app) fn apply_desktop_event(
        &mut self,
        event: DesktopEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        match event {
            DesktopEvent::Timeline(event) => self.apply_live_timeline_batch(vec![event], cx).dirty,
            DesktopEvent::SessionUpdated(session) => {
                // A snapshot that raced a removal describes a row the sidebar
                // no longer has: a deletion the runtime has not answered yet,
                // or one it has already committed. Rebuilding the row from it
                // is how a deleted session comes back, so the update — and the
                // delegated registry write its unknown branch performs — stops
                // here for a session the sidebar is hiding.
                let hidden = self.session_hidden_from_sidebar(session.id.as_str());
                // A live snapshot is the one row source that is not the
                // authoritative root list, so it is also how another client's
                // archive first reaches this workbench. The root list omits an
                // archived session (and a deleted one) by construction; the
                // snapshot has to answer the same question here, before the
                // unknown branch below parks it among the delegated rows.
                // Otherwise the row the TUI archived stayed drawn with an
                // "Archived" badge, off no list but this one.
                if !session_belongs_on_sidebar(&session) {
                    let control_cleared = self
                        .session_active_controls
                        .remove(session.id.as_str())
                        .is_some();
                    if self.is_bot_session_record(&session) {
                        let bot_topic_changed =
                            !hidden && self.bot_shell.sync_home_session_snapshot(&session);
                        if let Some(existing) =
                            self.sessions.iter_mut().find(|s| s.id == session.id)
                        {
                            existing.archived_at_ms = session.archived_at_ms;
                            existing.updated_at_ms = session.updated_at_ms;
                        }
                        return (self.bot_shell.bot_mode && bot_topic_changed) || control_cleared;
                    }
                    let row_dropped = !hidden && self.has_tracked_session_row(session.id.as_str());
                    if row_dropped {
                        self.forget_session_row(session.id.as_str());
                        self.reconcile_sidebar_state();
                        self.queue_ui_state();
                    }
                    return row_dropped || control_cleared;
                }
                let session_id = session.id.clone();
                let previous_session = self.registered_session(session.id.as_str());
                let sidebar_changed =
                    !hidden && session_snapshot_sidebar_changed(previous_session, &session);
                let selected_projection_changed = !hidden
                    && self
                        .selected_session_id
                        .as_ref()
                        .is_some_and(|selected| selected == &session.id)
                    && previous_session.is_none_or(|existing| existing.state != session.state);
                let changed =
                    !hidden && previous_session.is_none_or(|existing| existing != &session);
                let unknown = !hidden && previous_session.is_none();
                // A turn boundary is what auto-continue reacts to, and it belongs
                // to the session that changed — not only to the selected one.
                // The render path used to pick up a background session's
                // finished turn because a pane happened to show it; that made a
                // repaint decide whether a countdown started. The sync only
                // reads cached state and probes on a backoff, so an ordinary
                // field change costs a couple of map lookups.
                let turn_completed_hook_payload = (!hidden
                    && previous_session.is_some_and(|existing| {
                        existing.display_state() == AgentSessionState::Running
                    })
                    && matches!(
                        session.display_state(),
                        AgentSessionState::Idle
                            | AgentSessionState::NeedsInput
                            | AgentSessionState::Error
                    ))
                .then(|| {
                    serde_json::json!({
                        "sessionId": session.id.as_str(),
                        "workspaceId": session.workspace_id.as_str(),
                        "state": format!("{:?}", session.display_state()),
                    })
                });
                let turn_revision_changed = !hidden
                    && previous_session.is_none_or(|existing| {
                        existing.state != session.state
                            || existing.updated_at_ms != session.updated_at_ms
                    });
                let theme_authoring_turn_finished = !hidden
                    && previous_session.is_some_and(|existing| {
                        existing.display_state() == AgentSessionState::Running
                    })
                    && session.display_state() == AgentSessionState::Idle;
                let turn_started_running = !hidden
                    && session.display_state() == AgentSessionState::Running
                    && previous_session.is_none_or(|existing| {
                        existing.display_state() != AgentSessionState::Running
                    });
                if let Some(payload) = turn_completed_hook_payload {
                    self.plugin_slots
                        .enqueue_hook_event("session.turnCompleted", payload);
                    self.refresh_agent_token_usage(&session_id, cx);
                    self.refresh_session_turn_token_usage(&session_id, cx);
                }
                if turn_started_running {
                    self.refresh_agent_token_usage(&session_id, cx);
                }
                if theme_authoring_turn_finished {
                    self.on_live_theme_authoring_turn_completed(&session_id, cx);
                }
                let bot_topic_changed =
                    !hidden && self.bot_shell.sync_home_session_snapshot(&session);
                // A terminal turn that ended while the reader was elsewhere
                // raises the unread mark here: this snapshot is the only place
                // the CLI's own completion reaches the workbench. The row is
                // already compared above, so this is the last use of the
                // previous snapshot and the only mutation before the upsert.
                // `upsert_session_snapshot` invalidates the cached projection
                // itself, and the branch below handles the unknown row, so the
                // mark only has to be raised.
                let previous_unread_ids = (!hidden && self.remote_client.is_some())
                    .then(|| self.unread_agent_completion_session_ids.clone());
                let terminal_unread_changed = !hidden
                    && self.mark_terminal_completions_unread(std::slice::from_ref(&session));
                if terminal_unread_changed && let Some(previous) = previous_unread_ids {
                    let newly_unread = self.collect_unsynced_remote_unread_additions(&previous);
                    self.sync_remote_sessions_unread(newly_unread, true, cx);
                }
                let running_cleared_unread = !hidden
                    && session.display_state() == AgentSessionState::Running
                    && self.mark_project_session_read_and_sync(&session.id, cx);
                if terminal_unread_changed || running_cleared_unread {
                    self.publish_sidebar_invalidation();
                }
                if changed {
                    if self.is_side_chat_session_id(session.id.as_str()) {
                        self.upsert_session_snapshot(session);
                    } else if unknown {
                        let session = self.reconcile_pending_new_session_title(session);
                        self.delegated_sessions
                            .insert(session_id.as_str().to_string(), session);
                        self.delegated_roots_dirty = true;
                        // A session the workbench cannot place is another
                        // client's creation as often as it is a child whose
                        // page has not arrived, and only the authoritative root
                        // list can say which. The pass is woken rather than
                        // waiting out its interval, so a creation is drawn when
                        // it is announced.
                        self.delegated_refresh_wake.notify_one();
                        self.refresh_delegated_sessions(cx);
                    } else {
                        self.upsert_session_snapshot(session);
                    }
                    if sidebar_changed {
                        self.reconcile_sidebar_state();
                    }
                    if selected_projection_changed
                        || (turn_revision_changed && self.auto_continue_enabled(&session_id))
                    {
                        self.sync_auto_continue_for_session(&session_id, cx);
                    }
                }
                let control_cleared = !hidden
                    && self
                        .registered_session(session_id.as_str())
                        .is_some_and(|registered| {
                            !session_can_hold_turn_scoped_control(
                                registered,
                                self.sidebar_session_row_state(registered),
                            )
                        })
                    && self.clear_turn_scoped_active_controls(session_id.as_str());
                if selected_projection_changed
                    && (self.is_bot_stage_open()
                        || !should_defer_timeline_streaming_work(
                            &self.ui_state.workbench.active_tab,
                            self.new_session_open,
                        ))
                {
                    self.refresh_last_timeline_size();
                }
                (self.is_bot_stage_open() && (changed || control_cleared || bot_topic_changed))
                    || (self.is_bot_sidebar_active() && bot_topic_changed)
                    || session_update_should_repaint(
                        &self.ui_state.workbench.active_tab,
                        self.new_session_open,
                        changed || control_cleared || terminal_unread_changed,
                        sidebar_changed || control_cleared || terminal_unread_changed,
                    )
            }
            DesktopEvent::SessionsRemoved(session_ids) => {
                // The row is gone, so no snapshot will describe it. The ids are
                // promoted to the deletion tombstone, which is what keeps a read
                // issued before the deletion from rebuilding the row, and the
                // list is reloaded so the rest of the removal is authoritative.
                let removed = session_ids
                    .iter()
                    .map(|session_id| session_id.as_str().to_string())
                    .collect::<BTreeSet<_>>();
                let removed_selected = self
                    .selected_session_id
                    .as_ref()
                    .is_some_and(|selected| removed.contains(selected.as_str()));
                self.deleted_session_ids.extend(removed.iter().cloned());
                self.on_live_theme_authoring_sessions_removed(&removed, cx);
                self.optimistically_removed_session_ids
                    .retain(|session_id| !removed.contains(session_id));
                self.pending_session_deletion_ids
                    .retain(|session_id| !removed.contains(session_id));
                self.remote_pending_submission_keys
                    .retain(|_, session_id| !removed.contains(session_id.as_str()));
                self.session_active_controls
                    .retain(|session_id, _| !removed.contains(session_id));
                if removed_selected {
                    self.clear_child_agent_context();
                    self.selected_session_id = None;
                    self.timeline = TimelineModel::default();
                    self.timeline_scroll =
                        gpui::ListState::new(0, gpui::ListAlignment::Top, px(0.0));
                    self.runtime_selection = None;
                    self.token_usage = None;
                    self.session_turn_usage = Rc::new(Vec::new());
                    self.session_turn_usage_map.clear();
                }
                self.sessions
                    .retain(|session| !removed.contains(session.id.as_str()));
                self.delegated_sessions
                    .retain(|session_id, _| !removed.contains(session_id));
                self.side_chat_sessions_by_id
                    .retain(|session_id, _| !removed.contains(session_id));
                self.side_chat_pane_views
                    .retain(|session_id, _| !removed.contains(session_id));
                self.secondary_session_companions
                    .retain(|session_id, _| !removed.contains(session_id));
                self.ui_state
                    .session
                    .side_chat_sessions
                    .retain(|parent, side| !removed.contains(parent) && !removed.contains(side));
                self.delegated_tree
                    .retain(|session_id, _| !removed.contains(session_id));
                // Keep Bot mode on the active Bot's home topic when a direct
                // sub-topic is deleted (including from another client), instead
                // of leaving `selected_session_id` blank.
                if self.bot_shell.bot_mode {
                    let mut removed_active_bot_id = None;
                    for (bot_id, topics) in self.bot_shell.home_sessions_by_bot.iter_mut() {
                        topics.retain(|t| !removed.contains(t.session_id.as_str()));
                        if self
                            .bot_shell
                            .selected_session_by_bot
                            .get(bot_id)
                            .is_some_and(|sid| removed.contains(sid.as_str()))
                        {
                            self.bot_shell.selected_session_by_bot.remove(bot_id);
                            if self.bot_shell.space_target.as_ref()
                                == Some(&bot_wiring::BotSpaceTarget::Bot(bot_id.clone()))
                            {
                                removed_active_bot_id = Some(bot_id.clone());
                            }
                        }
                    }
                    self.bot_shell
                        .selected_home_sessions
                        .retain(|t| !removed.contains(t.session_id.as_str()));
                    if let Some(bot_id) = removed_active_bot_id
                        && let Some(home_sid) = self
                            .bot_shell
                            .bots
                            .iter()
                            .find(|b| b.id == bot_id)
                            .and_then(|b| b.home_session_id.clone())
                        && !removed.contains(home_sid.as_str())
                    {
                        self.restore_bot_home_topic_after_removal(&bot_id, home_sid, cx);
                    }
                }
                self.reconcile_sidebar_state();
                self.publish_sidebar_invalidation();
                self.queue_ui_state();
                self.load_agent_overview(cx);
                true
            }
            DesktopEvent::SessionInterrupted(session_id) => {
                // Any client (mobile, TUI, IM, or desktop) stopping a running
                // turn pauses only the continuation that would follow that
                // stopped turn, leaving the session's auto-continue preference
                // intact for subsequent turns.
                let had_countdown = self
                    .auto_continue_countdowns
                    .contains_key(session_id.as_str());
                self.pause_next_auto_continue(&session_id, cx);
                let control_cleared = self.clear_turn_scoped_active_controls(session_id.as_str());
                had_countdown || control_cleared
            }
            DesktopEvent::MessageSubmission(event) => match event {
                vibex_core::MessageSubmissionLiveEvent::Queued(pending) => {
                    self.apply_remote_pending_message_submission(pending)
                }
                vibex_core::MessageSubmissionLiveEvent::Settled {
                    session_id,
                    message_idempotency_key,
                    status,
                    ..
                } => self.settle_remote_pending_message_submission(
                    &session_id,
                    &message_idempotency_key,
                    status,
                ),
            },
            DesktopEvent::Runtime(event) => {
                let tracked = self.selected_session_id.as_ref() == Some(&event.session_id)
                    || self.session_view_exists(&event.session_id);
                let changed = tracked && self.refresh_agent_token_usage(&event.session_id, cx);
                agent_projection_should_repaint(&self.ui_state.workbench.active_tab, changed)
            }
            DesktopEvent::RuntimeSelection(event) => {
                let changed = if self.selected_session_id.as_ref() == Some(&event.session_id)
                    || self.session_view_exists(&event.session_id)
                    || self
                        .side_chat_sessions_by_id
                        .contains_key(event.session_id.as_str())
                {
                    let session_id = event.session_id.clone();
                    self.apply_runtime_selection_state(&session_id, event.state, cx)
                } else {
                    false
                };
                agent_projection_should_repaint(&self.ui_state.workbench.active_tab, changed)
            }
            DesktopEvent::ProviderConfigChanged(event) => {
                self.management_view
                    .update(cx, |management, cx| management.refresh(cx));
                self.refresh_agent_auth_contexts(cx);
                self.refresh_remote_agent_updates(cx);
                match event.phase {
                    ProviderConfigChangePhase::ProfilesChanged => {
                        self.load_agent_configured_catalog(cx)
                    }
                    ProviderConfigChangePhase::RuntimeOptionsChanged => {
                        self.load_agent_runtime_catalog(cx)
                    }
                }
                false
            }
            DesktopEvent::PluginsChanged(event) => {
                match event {
                    vibex_core::RemotePluginChangedEvent::CatalogChanged => {
                        self.refresh_plugin_slots(cx);
                        if !self.handle_plugins_catalog_changed_for_theme_authoring(cx) {
                            if let Some(runtime) = self.plugin_runtime() {
                                let home_dir = runtime.config().home_dir.clone();
                                theme::reapply_installed_themes(&home_dir, None, cx);
                                self.reload_settings_theme_palette_cards(cx);
                                self.sync_workbench_window_backdrop_from_handle(cx);
                            } else {
                                self.sync_remote_plugin_themes(cx);
                            }
                        }
                        if self.management_matches_active_authority() {
                            self.management_view.update(cx, |management, cx| {
                                management.refresh_plugins_from_runtime_event(true, cx);
                            });
                        }
                    }
                    vibex_core::RemotePluginChangedEvent::SettingsChanged { plugin_id } => {
                        self.plugin_slots
                            .notify_plugin_settings_changed(plugin_id.as_str(), cx);
                        if self.management_matches_active_authority() {
                            self.management_view.update(cx, |management, cx| {
                                management.refresh_plugins_from_runtime_event(false, cx);
                            });
                        }
                    }
                }
                false
            }
            DesktopEvent::ModelGateway(event) => {
                // Only the Config Center draws a running request, so the work
                // is forwarded there only when Config Center targets the same
                // authority that emitted this event.
                if self.management_matches_active_authority() {
                    self.management_view.update(cx, |management, cx| {
                        management.apply_gateway_event(event.clone(), cx)
                    });
                }
                // A failover prompt is the one gateway event the conversation
                // itself has to show: it is a question about the turn that is
                // running, and its answer decides how that turn is served.
                match event {
                    vibex_core::GatewayEvent::FailoverAsked(prompt) => {
                        self.show_failover_prompt(prompt, cx);
                        true
                    }
                    vibex_core::GatewayEvent::FailoverSwitched {
                        model,
                        from_name,
                        to_name,
                        ..
                    } => {
                        let message = failover_switched_label(
                            self.resolved_locale(),
                            &model,
                            &from_name,
                            &to_name,
                        );
                        self.failover_notices.push(FailoverNotice {
                            message,
                            expires_at_ms: vibex_core::unix_timestamp_ms() + 8_000,
                        });
                        self.retire_failover_notices(cx);
                        true
                    }
                    vibex_core::GatewayEvent::FailoverSettled { ref prompt_id, .. }
                        if self
                            .failover_countdown
                            .as_ref()
                            .is_some_and(|countdown| &countdown.prompt.id == prompt_id) =>
                    {
                        self.failover_countdown = None;
                        self.failover_countdown_task = None;
                        true
                    }
                    _ => false,
                }
            }
            DesktopEvent::UsageInvalidated => {
                let visible = self.ui_state.workbench.active_tab == "usage";
                self.usage_view
                    .update(cx, |usage, cx| usage.invalidate(visible, cx));
                self.refresh_visible_sessions_token_usage(cx);
                visible
            }
            DesktopEvent::AgentQuotaUpdated(quota) => {
                let key = quota.agent_id.as_str().to_string();
                self.agent_quota_loading.remove(&key);
                self.agent_subscription_quotas.insert(key, *quota);
                true
            }
            DesktopEvent::AgentQuotaLimitNotice(notice) => {
                self.present_agent_quota_limit_notice(&notice, cx);
                false
            }
            DesktopEvent::Lagged {
                stream,
                skipped,
                refetch,
            } => {
                let defer_streaming_work = !self.is_bot_stage_open()
                    && should_defer_timeline_streaming_work(
                        &self.ui_state.workbench.active_tab,
                        self.new_session_open,
                    );
                // A gap is reported by the repair that follows it, not by the
                // manager's note line: the panel is not open most of the time,
                // so a note there would either go unseen or wait until a reader
                // happened to look, long after the stream was whole again.
                self.live_stream_lagged = Some(LiveStreamLagged { skipped });
                if refetch.timeline {
                    self.timeline.mark_lagged();
                }
                if refetch.runtime
                    && let Some(session_id) = self.selected_session_id.clone()
                {
                    self.refresh_agent_token_usage(&session_id, cx);
                    self.refresh_session_turn_token_usage(&session_id, cx);
                }
                if refetch.timeline || refetch.runtime_selection {
                    self.timeline.mark_lagged();
                    if !defer_streaming_work {
                        self.refresh_selected_agent_timeline(cx);
                    }
                }
                if refetch.usage {
                    let visible = self.ui_state.workbench.active_tab == "usage";
                    self.usage_view
                        .update(cx, |usage, cx| usage.invalidate(visible, cx));
                    self.refresh_visible_sessions_token_usage(cx);
                }
                // The fanout is the stream a creation rides. A gap in it means
                // a session snapshot that no later event names was dropped —
                // and with it the row the sidebar should have drawn — so the
                // authoritative root list is re-read rather than patched. The
                // same gap can swallow the ids a committed deletion published,
                // which is the other reason this list is the one to refetch.
                if matches!(stream, DesktopEventStream::Fanout) {
                    self.load_agent_overview(cx);
                }
                true
            }
            DesktopEvent::Shutdown => false,
        }
    }

    /// Moves `timeline_scroll` by `distance` pixels (positive = downward,
    /// negative = upward) using [`gpui::ListState::scroll_to`] (`Scroll::Jump`)
    /// rather than `scroll_by` (`Scroll::Continuous`).
    ///
    /// Programmatic steps must not register as continuous wheel scrolls, which
    /// promote `gpui::list` to a list scroll layer mid-render.
    pub(in crate::app) fn scroll_timeline_by_pixels_jump(&self, distance: f32) {
        if !distance.is_finite() || distance == 0.0 || self.timeline_row_sizes.is_empty() {
            return;
        }
        let current = self.timeline_scroll.logical_scroll_top();
        let row_count = self.timeline_row_sizes.len();
        let start_px: f32 = self
            .timeline_row_sizes
            .iter()
            .take(current.item_ix.min(row_count))
            .map(|row| f32::from(row.height).max(0.0))
            .sum::<f32>()
            + if current.item_ix < row_count {
                f32::from(current.offset_in_item).max(0.0)
            } else {
                0.0
            };
        let target_px = (start_px + distance).max(0.0);
        let mut remaining = target_px;
        let mut item_ix = 0_usize;
        let mut offset_in_item = 0.0_f32;
        while item_ix < row_count {
            let row_h = f32::from(self.timeline_row_sizes[item_ix].height).max(0.0);
            if remaining < row_h {
                offset_in_item = remaining;
                break;
            }
            remaining -= row_h;
            item_ix += 1;
        }
        self.timeline_scroll.scroll_to(gpui::ListOffset {
            item_ix,
            offset_in_item: px(offset_in_item),
        });
    }

    /// Applies a reveal the last prepaint could not, and clears it.
    ///
    /// A `ListState` cannot be moved from inside its own prepaint, so the reveal
    /// parks the distance there and this applies it on the next render, before
    /// the element is built.
    pub(in crate::app) fn apply_pending_timeline_reveal(&mut self) {
        let delta = std::mem::replace(&mut self.pending_timeline_reveal_delta, px(0.0));
        if delta == px(0.0) {
            return;
        }
        self.scroll_timeline_by_pixels_jump(-f32::from(delta));
    }

    /// Prints a frame's scroll move when `VIBEX_TIMELINE_TRACE` is set.
    ///
    /// A reader should only ever see the distance their wheel asked for. Every
    /// other move — an anchor restore, a seed, a follow resumed late — is named
    /// here with the state that explains it, so a report of "the transcript
    /// jumped" can point at the code that did it instead of the list's layout.
    ///
    /// The variable is either `1` (the terminal, the original behaviour) or a
    /// path. A file is the only way a report can be gathered from a build that
    /// runs in someone else's terminal — or from a run that ends in a panic,
    /// where the terminal scrollback goes with the process — so the trace is
    /// appended to it, one flushed line per reported frame.
    #[cfg(debug_assertions)]
    pub(in crate::app) fn trace_timeline_scroll(&mut self) {
        let Some(sink) = std::env::var_os("VIBEX_TIMELINE_TRACE") else {
            return;
        };
        let offset = self.timeline_scroll.scroll_px_offset_for_scrollbar().y;
        let expected = std::mem::take(&mut self.timeline_trace.expected);
        let last = std::mem::replace(&mut self.timeline_trace.last_offset, offset);
        let observed = offset - last;
        let unexplained = observed - expected;
        let viewport = self.timeline_scroll.viewport_bounds().size.height;
        let max_offset = self.timeline_scroll.max_offset_for_scrollbar().y;
        let at_edge = offset >= px(0.0)
            || (max_offset > px(0.0)
                && offset <= -(max_offset + px(self.timeline_list_padding_top_px)));
        if expected == px(0.0) && unexplained.abs() <= px(2.0) {
            self.timeline_trace.last_offset = offset;
            return;
        }
        self.timeline_trace.frames += 1;
        let table = self
            .timeline_row_sizes
            .iter()
            .map(|row| row.height)
            .sum::<Pixels>();
        // Where the painted rows disagree with the table, name them: the table
        // decides what this view asks the list for, and the list decides what can
        // be scrolled to, so a row they disagree about is a document whose end is
        // not where either of them says it is.
        let mut mismatched = String::new();
        if (table - (max_offset + viewport)).abs() > table * 0.05 {
            for (ix, row) in self.timeline_row_sizes.iter().enumerate() {
                if let Some(painted) = self
                    .timeline_scroll
                    .bounds_for_item(ix)
                    .map(|bounds| bounds.size.height)
                    && (painted - row.height).abs() > px(4.0)
                {
                    mismatched.push_str(&format!(
                        "{ix}:{:.0}/{:.0} ",
                        f32::from(row.height),
                        f32::from(painted)
                    ));
                }
            }
        }
        let line = format!(
            "TLSCROLL n={} offset={offset:?} observed={observed:?} expected={expected:?} unexplained={unexplained:?} at_edge={at_edge} follow={} rows={} count={} width={:?} viewport={viewport:?} max={max_offset:?} sum={table:?} mism=[{mismatched}] top={}:{} ay={:?} tail={} layers={} seeds={} hintw={} settle={} anim={} hang={} pending_anchor={} pending_latest={} pending_reveal={:?}",
            self.timeline_trace.frames,
            self.timeline_follow.following_bottom,
            self.timeline_row_sizes.len(),
            self.timeline_scroll.item_count(),
            self.timeline_list_seen_width,
            self.timeline_scroll.logical_scroll_top().item_ix,
            self.timeline_scroll.logical_scroll_top().offset_in_item,
            self.timeline_scroll
                .bounds_for_item(self.timeline_scroll.logical_scroll_top().item_ix)
                .map(|bounds| bounds.origin.y),
            self.timeline_scroll.is_following_tail(),
            std::env::var("GPUI_SCROLL_LAYERS").unwrap_or_else(|_| "1".into()),
            self.timeline_trace.seeds,
            self.timeline_list_hint_width.is_some(),
            self.timeline_disclosure_settle_frames,
            self.timeline_disclosure_animating,
            self.timeline_rows_hang_from_bottom(),
            self.timeline_scroll_anchor_pending,
            self.timeline_scroll_to_latest_pending,
            self.pending_timeline_reveal_delta,
        );
        if sink == std::ffi::OsStr::new("1") {
            eprintln!("{line}");
            return;
        }
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&sink)
            && let Err(error) = writeln!(file, "{line}")
        {
            eprintln!("VIBEX_TIMELINE_TRACE cannot append to the trace file: {error}");
        }
    }

    #[cfg(not(debug_assertions))]
    pub(in crate::app) fn trace_timeline_scroll(&mut self) {}

    /// Keeps the list's row count and height hints in step with the table.
    ///
    /// `gpui::list` owns the rows it lays out, so a table it does not know about
    /// renders nothing, and a row it was given no hint for contributes no height
    /// to the document. The count and the hints therefore both come from the
    /// table; what the list measures while it draws replaces the hint row by row.
    pub(in crate::app) fn sync_timeline_list_rows(&mut self) {
        // Following is the list's decision as much as this view's: a list still in
        // tail mode re-pins itself to the end on the next layout, which is a jump
        // back to the bottom however the wheel got there.
        if !self.timeline_follow.following_bottom && self.timeline_scroll.is_following_tail() {
            self.timeline_scroll.pause_following_tail();
        }
        let rows = self.timeline_row_sizes.len();
        let count = self.timeline_scroll.item_count();
        let width = self.timeline_scroll.viewport_bounds().size.width;
        let width_changed = width != self.timeline_list_seen_width;
        let hints_missing = width > px(0.0) && self.timeline_list_hint_width != Some(width);
        // Steady-state fast path: compare turn ids in place without cloning a
        // fresh `Vec<String>` of every turn id in a long conversation.
        if !width_changed
            && rows == count
            && !hints_missing
            && self.conversation_turns_cache.len() == self.timeline_list_synced_turn_ids.len()
            && self
                .conversation_turns_cache
                .iter()
                .zip(self.timeline_list_synced_turn_ids.iter())
                .all(|(turn, synced_id)| turn.id == *synced_id)
        {
            return;
        }
        let turn_ids: Vec<String> = self
            .conversation_turns_cache
            .iter()
            .map(|turn| turn.id.clone())
            .collect();
        // Once `gpui-fast`'s list has been seeded at a non-zero width, a later
        // width change does NOT lose item height hints: `ItemHeightHint` is
        // retained across width changes and `Measure(true)` lists enter
        // `DeferredMeasure` (4ms/frame incremental re-measurement with
        // proportional estimate rescaling and anchor preservation). Re-seeding
        // with `reset_with_uniform_height` + synchronous `measure_all()` would
        // destroy those scaled estimates and stall a full frame.
        if width_changed {
            self.timeline_list_seen_width = width;
            let already_seeded = self.timeline_list_hint_width.is_some() && width > px(0.0);
            if rows > count {
                let added = rows - count;
                let previous = &self.timeline_list_synced_turn_ids;
                let prepended =
                    count > 0 && previous.len() == count && turn_ids[added..] == previous[..];
                let hint_slice = if prepended {
                    self.timeline_scroll.splice(0..0, added);
                    &self.timeline_row_sizes[..added]
                } else {
                    self.timeline_scroll.splice(count..count, added);
                    &self.timeline_row_sizes[count..]
                };
                if let Some(hint) = timeline_row_height_hint(hint_slice) {
                    let _ = self
                        .timeline_scroll
                        .clone()
                        .with_uniform_item_height(hint.max(px(1.0)));
                }
                if already_seeded {
                    self.timeline_list_hint_width = Some(width);
                    self.timeline_list_seed_pending = false;
                } else {
                    self.timeline_list_hint_width = None;
                    self.timeline_list_seed_pending = true;
                }
                self.timeline_list_synced_turn_ids = turn_ids;
                return;
            }
            if already_seeded && rows == count && turn_ids == self.timeline_list_synced_turn_ids {
                self.timeline_list_hint_width = Some(width);
                self.timeline_list_seed_pending = false;
                return;
            }
            self.timeline_list_hint_width = None;
            self.timeline_list_seed_pending = true;
            self.timeline_list_synced_turn_ids = turn_ids;
            return;
        }
        let ids_changed = turn_ids != self.timeline_list_synced_turn_ids;
        if rows == count && !hints_missing && !ids_changed {
            return;
        }
        // A splice appended rows the list has not measured, so the hints are
        // marked lost. But the count now agrees and the ids are unchanged: the
        // rows above the reader still hold their measured heights, and the new
        // rows sit below the fold. Re-seeding the whole table here would re-hint
        // those measured rows with the mean and move the reader's place a second
        // time. Leave the list alone — the appended rows measure themselves when
        // they scroll into view — and record the width so the next frame does
        // not reset either. A genuine width wipe still goes through the reset
        // below, because there the list has already dropped every hint itself.
        if hints_missing
            && !width_changed
            && !self.timeline_list_seed_pending
            && rows == count
            && rows > 0
            && !ids_changed
        {
            self.timeline_list_hint_width = Some(width);
            return;
        }
        // A pure append splices the new rows onto the end instead of resetting
        // the whole table. `reset_with_uniform_height` re-hints *every* row with
        // the mean height, including the measured ones above the reader: the
        // list resolves their offset through those hints, so a turn arriving
        // below the fold moved the reader's place by the difference between the
        // mean and what those rows really measure — a jump on every live turn
        // while the session runs. A splice keeps the untouched rows' measured
        // heights and leaves the anchor alone (the append is below it), and
        // `with_uniform_item_height` only fills `size_hint: None` entries so
        // existing rows keep their exact heights while appended rows gain real
        // extent.
        let splice_ends = !hints_missing && rows != count && count > 0 && rows > 0 && {
            let previous = &self.timeline_list_synced_turn_ids;
            previous.len() == count && rows > count && turn_ids[..count] == previous[..]
        };
        if splice_ends {
            let added = rows - count;
            self.timeline_scroll.splice(count..count, added);
            let seeded =
                if let Some(hint) = timeline_row_height_hint(&self.timeline_row_sizes[count..]) {
                    let _ = self
                        .timeline_scroll
                        .clone()
                        .with_uniform_item_height(hint.max(px(1.0)));
                    true
                } else {
                    false
                };
            self.timeline_list_synced_turn_ids = turn_ids;
            if !seeded {
                // The spliced rows carry no hint yet. Mark the hints lost so the
                // next frame runs; it finds the count agreeing and the ids
                // unchanged, and records the width without re-seeding (above).
                self.timeline_list_hint_width = None;
            }
            return;
        }
        // A page that landed *above* the reader takes the same treatment from the
        // other end: `splice(0..0, added)` inserts its rows and shifts every
        // anchor by their count, so the reader keeps the row they were on and
        // every existing height survives. Crucially, `splice` inserts new items
        // with `size_hint: None` (0px height in the list's SumTree); with zero
        // overdraw, `ListState::scroll` then sees 0px above `item_ix = added`
        // and `SumTree::find(Height(0), Bias::Right)` skips past all 0px rows
        // right back to `item_ix = added`, permanently trapping upward wheel
        // scrolling at the old top boundary. `with_uniform_item_height` fills
        // only those `None` hints while preserving every already-measured row's
        // exact `size_hint`, so the reader does not jump and can immediately
        // scroll up into the prepended turns.
        let splice_head = !hints_missing && count > 0 && rows > count && {
            let previous = &self.timeline_list_synced_turn_ids;
            previous.len() == count && turn_ids[rows - count..] == previous[..]
        };
        if splice_head {
            let added = rows - count;
            self.timeline_scroll.splice(0..0, added);
            let seeded =
                if let Some(hint) = timeline_row_height_hint(&self.timeline_row_sizes[..added]) {
                    let _ = self
                        .timeline_scroll
                        .clone()
                        .with_uniform_item_height(hint.max(px(1.0)));
                    true
                } else {
                    false
                };
            self.timeline_list_synced_turn_ids = turn_ids;
            if !seeded {
                self.timeline_list_hint_width = None;
            }
            return;
        }
        // A row the list has never measured contributes nothing to the extent,
        // so a list without hints reports a document only as tall as the rows it
        // has measured — the scrollbar has no thumb, `scroll_to_end` stops at the
        // last measured row, and the extent jumps by a row's height every time
        // the reader scrolls one into view. `reset_with_uniform_height` is the
        // one published entry point that seeds a hint for every row.
        //
        // The reset also drops the list's scroll anchor, and a list without one
        // starts at its first row. The anchor is a row index plus the offset
        // inside it, so it is both exact across the reset and the only thing
        // that survives it: a reader further up keeps the row they were reading
        // instead of being thrown to the top of the conversation, and a reader
        // on the live edge is sent back to the end.
        let held_anchor = (!self.timeline_follow.following_bottom)
            .then(|| self.timeline_scroll.logical_scroll_top());
        let hint = timeline_row_height_hint(&self.timeline_row_sizes).unwrap_or(px(0.0));
        self.timeline_list_seed_pending = false;
        #[cfg(debug_assertions)]
        {
            self.timeline_trace.seeds += 1;
        }
        self.timeline_scroll
            .reset_with_uniform_height(rows, hint.max(px(1.0)));
        match held_anchor {
            Some(anchor) => self.timeline_scroll.scroll_to(anchor),
            None => self.timeline_scroll.scroll_to_end(),
        }
        self.timeline_list_synced_turn_ids = turn_ids;
        // The hints only survive a layout that sees the same width as the last
        // one, which is why a width this frame changed is not recorded: the next
        // frame seeds again and its layout keeps the result.
        if width > px(0.0) && !width_changed {
            self.timeline_list_hint_width = Some(width);
        }
        // One hint for every row is only a stand-in, and the first time a row is
        // laid out its real height replaces it. For the row under the reader that
        // is a move: the anchor sits a distance into a box that just changed size.
        // A window small enough to lay out in one pass is measured that way, so
        // the rows are exact before the reader scrolls into them. Long windows
        // keep the visible-only layout, where the cost of exactness is the whole
        // transcript.
        if rows <= TIMELINE_MEASURE_ALL_MAX_ROWS {
            let _ = self.timeline_scroll.clone().measure_all();
        }
    }

    pub(in crate::app) fn rebuild_timeline_sizes(&mut self) -> bool {
        self.timeline_pending_turn_heights.clear();
        let revision = self.timeline.revision;
        let turns = self.conversation_turns_cached();
        self.streaming_row_state = turns
            .last()
            .and_then(|turn| self.streaming_timeline_row_state(turn));
        let active_turn_ids = turns
            .iter()
            .map(|turn| turn.id.as_str())
            .collect::<BTreeSet<_>>();
        self.timeline_measured_turn_heights
            .retain(|turn_id, _| active_turn_ids.contains(turn_id.as_str()));
        self.timeline_measured_turn_layout_signatures
            .retain(|turn_id, _| active_turn_ids.contains(turn_id.as_str()));
        self.timeline_settled_turn_measured_fingerprints
            .retain(|turn_id, _| active_turn_ids.contains(turn_id.as_str()));
        self.timeline_streaming_shrink_candidates
            .retain(|turn_id, _| active_turn_ids.contains(turn_id.as_str()));
        self.timeline_estimated_turn_heights
            .retain(|turn_id, _| active_turn_ids.contains(turn_id.as_str()));
        self.timeline_process_units_cache
            .retain(|turn_id, _| active_turn_ids.contains(turn_id.as_str()));
        let content_width = session_content_max_width(self.ui_state.session.content_width)
            .unwrap_or(AGENT_CONTENT_STANDARD_MAX_WIDTH);
        let mut row_sizes = Vec::with_capacity(turns.len());
        let last_index = turns.len().saturating_sub(1);
        let same_shape = self.timeline_row_sizes.len() == turns.len();
        for (index, turn) in turns.iter().enumerate() {
            // Measured turns already know their real extent; re-estimating them
            // would rescan every row body for nothing.
            let mut height = match self.timeline_measured_turn_heights.get(&turn.id).copied() {
                Some(measured) => measured,
                None => self.estimated_timeline_turn_height_cached(turn),
            };
            // The turn that is still streaming only grows. An estimate replaced by
            // a measurement can be shorter, and taking that drop moves everything
            // below it up by the difference — on a long turn, a third of a screen
            // in the middle of a read. The row keeps its height until the turn is
            // over, which is also the only point its extent can legitimately
            // settle.
            if index == last_index
                && same_shape
                && !timeline_turn_finished(turn)
                && let Some(previous) = self.timeline_row_sizes.get(index)
            {
                height = height.max(f32::from(previous.height));
            }
            row_sizes.push(size(px(content_width), px(height)));
        }
        // The table is current for this projection whichever way the comparison
        // goes, so the stamp is refreshed on both paths.
        self.timeline_row_sizes_revision = revision;
        if self.timeline_row_sizes.as_ref() == &row_sizes {
            return false;
        }
        self.timeline_row_sizes = Rc::new(row_sizes);
        true
    }

    /// Drops every height measured against the layout being replaced.
    ///
    /// For changes that really do invalidate the measurements — a new content
    /// width cap, a display mode that reshapes the rows, a restored view whose
    /// geometry differs — not for a pane that merely resized. A resize keeps
    /// its measurements as the seed the next prepaint corrects; see
    /// [`Self::retarget_timeline_layout_width`]. The process units go with the
    /// turn heights because their wrapping follows the same content box.
    pub(in crate::app) fn invalidate_timeline_layout_measurements(&mut self) {
        self.timeline_measured_turn_heights.clear();
        self.timeline_measured_turn_layout_signatures.clear();
        self.timeline_settled_turn_measured_fingerprints.clear();
        self.timeline_turn_views.clear();
        self.timeline_streaming_shrink_candidates.clear();
        self.timeline_pending_turn_heights.clear();
        self.timeline_estimated_turn_heights.clear();
        self.timeline_turn_layout_signature_cache.clear();
        self.timeline_process_unit_heights.clear();
        self.timeline_process_units_cache.clear();
        self.timeline_group_row_heights.clear();
        self.timeline_row_sizes = Rc::new(Vec::new());
        // A height prepaint parked for this view was measured against the layout
        // being dropped, so replaying it would restore the old extent.
        self.invalidate_deferred_timeline_turn_heights();
    }

    /// Records the width a pane measured against the view that painted it.
    ///
    /// The borrowed view usually is the measured one, but a pane can paint after
    /// the swap has already handed the borrowed slot back, so the width has to
    /// be routed by session id rather than by "whatever is borrowed now".
    pub(in crate::app) fn sync_session_view_layout_width(
        &mut self,
        session_id: Option<&VibexSessionId>,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        if !width.is_finite() || width <= 0.0 {
            return;
        }
        let width = width.round();
        let Some(session_id) = session_id else {
            self.sync_timeline_layout_width(width, cx);
            return;
        };
        if self.view_session_id.as_ref() == Some(session_id) {
            self.sync_timeline_layout_width(width, cx);
            return;
        }
        let current = self
            .session_views
            .get(session_id.as_str())
            .and_then(|view| view.timeline_layout_width);
        if !timeline_layout_width_changed(current, Some(width)) {
            return;
        }
        let session_id = session_id.clone();
        self.with_session_view(&session_id, |this| {
            this.sync_timeline_layout_width(width, cx)
        });
    }

    /// Proactively aligns the borrowed session view's `timeline_layout_width`
    /// with a known target width before the timeline renders this frame so
    /// `session_content_insets` and `user_message_body_max_width` are exact on
    /// frame 0 with zero one-frame reflow lag.
    pub(in crate::app) fn prepare_timeline_layout_width_for_frame(&mut self, width: f32) {
        if !width.is_finite() || width <= 0.0 {
            return;
        }
        let width = width.round();
        if !timeline_layout_width_changed(self.timeline_layout_width, Some(width)) {
            return;
        }
        let previous = self.estimated_timeline_content_width();
        self.timeline_layout_width = Some(width);
        if timeline_layout_width_changed(
            Some(previous),
            Some(self.estimated_timeline_content_width()),
        ) {
            self.retarget_timeline_layout_width();
        }
    }

    pub(in crate::app) fn sync_timeline_layout_width(
        &mut self,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        if !width.is_finite() || width <= 0.0 {
            return;
        }
        let width = width.round();
        let previous = self.estimated_timeline_content_width();
        let previous_insets = self.session_content_insets();
        self.timeline_layout_width = Some(width);
        let content_changed = timeline_layout_width_changed(
            Some(previous),
            Some(self.estimated_timeline_content_width()),
        );
        let insets_changed = self.session_content_insets() != previous_insets;
        // A sidebar or right-panel toggle can move the pane without changing
        // its capped content box or rail pinning. Keep the row table and
        // reading position untouched in that case.
        if !content_changed && !insets_changed {
            return;
        }
        if content_changed {
            self.retarget_timeline_layout_width();
        }
        self.notify_timeline_and_composer_surfaces(cx);
    }

    /// Re-points the timeline's row table at a new pane width.
    ///
    /// A width change is a reflow, not a reason to forget what has already been
    /// measured. The old code dropped every turn height here and rebuilt the
    /// table from the estimator, so a width that moves - the docked editor
    /// panel tweens its width over ~200ms, a resize seam moves every frame -
    /// repainted the timeline from estimates for its whole duration: rows were
    /// sized against a wrapping they no longer had (clipped where the content
    /// had grown, slack where it had shrunk), the extent jumped as the estimates
    /// replaced the measurements, and the table landed with a visible snap when
    /// the width settled.
    ///
    /// The measured heights stay instead, as the seed the next prepaint
    /// corrects: a stale measurement is still a rendering of the real document,
    /// while the estimator only knows its text. What is dropped is everything
    /// derived from the *old* content box - the memoized estimates (they are
    /// computed from the box now, see [`Self::estimated_timeline_chars_per_line`]),
    /// and the turn layout fingerprints and streaming shrink candidates that
    /// let a never-shrink hold carry an extent measured in another box across
    /// the reflow.
    ///
    /// Heights the current prepaint already parked are kept for the same
    /// reason: they were measured in the box being painted, not the one being
    /// left behind. Only a projection change drops those
    /// ([`Self::invalidate_timeline_layout_measurements`]).
    pub(in crate::app) fn retarget_timeline_layout_width(&mut self) {
        self.timeline_estimated_turn_heights.clear();
        self.timeline_turn_layout_signature_cache.clear();
        self.timeline_measured_turn_layout_signatures.clear();
        self.timeline_settled_turn_measured_fingerprints.clear();
        self.timeline_turn_views.clear();
        self.timeline_streaming_shrink_candidates.clear();
        self.rebuild_timeline_sizes();
    }

    pub(in crate::app) fn streaming_timeline_row_state(
        &self,
        turn: &TimelineConversationTurn,
    ) -> Option<StreamingRowStateCache> {
        if let Some(row) = turn
            .conclusion_row
            .iter()
            .chain(turn.process_rows.iter().rev())
            .find(|row| {
                row.streaming
                    && matches!(
                        row.kind,
                        TimelineRowKind::AgentMessage | TimelineRowKind::Reasoning
                    )
            })
        {
            return Some(StreamingRowStateCache {
                turn_id: turn.id.clone(),
                row_id: row.id.clone(),
                body_len: row.body.len(),
                body_chars: None,
            });
        }

        (self.ui_state.session.reasoning_display_mode == ReasoningDisplayMode::LatestAtBottom)
            .then_some(())
            .and(turn.live_status.as_ref())
            .map(|body| StreamingRowStateCache {
                turn_id: turn.id.clone(),
                row_id: format!("reasoning-live:{}", turn.id),
                body_len: body.len(),
                body_chars: None,
            })
    }

    pub(in crate::app) fn refresh_last_timeline_size(&mut self) -> bool {
        // Apply queued measurement corrections instead of dropping them: the
        // streaming branch below intentionally keeps the current virtual
        // extent, so a cleared batch would never be re-recorded and a
        // switched-to session could keep a blank band under its last row.
        self.apply_pending_timeline_row_heights();
        let turns = self.conversation_turns_cached();
        let Some(turn) = turns.last().cloned() else {
            self.streaming_row_state = None;
            return self.rebuild_timeline_sizes();
        };
        self.streaming_row_state = self.streaming_timeline_row_state(&turn);
        if self.timeline_row_sizes.len() != turns.len() {
            return self.rebuild_timeline_sizes();
        }
        let Some(current_height) = self
            .timeline_row_sizes
            .last()
            .map(|row_size| f32::from(row_size.height))
        else {
            return self.rebuild_timeline_sizes();
        };
        // Progress events often update an existing tool without changing its
        // visible geometry. Replacing the measured turn with an estimate on
        // each event makes bottom-follow alternate between the two extents.
        // Keep its geometry until prepaint measures the updated content, just
        // as the text-stream path does. New turns still start with estimates.
        if self.streaming_row_state.is_none() {
            self.remeasure_timeline_turn(&turn.id);
        }
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        let signature = self.timeline_turn_estimate_signature(&turn, process_expansion);
        self.timeline_estimated_turn_heights
            .insert(turn.id.clone(), (signature, current_height));
        false
    }

    pub(in crate::app) fn preserve_last_timeline_size_after_text_append(
        &mut self,
        previous_turn_count: usize,
        previous_turn_id: &str,
    ) -> bool {
        let turns = self.conversation_turns_cached();
        let Some(turn) = turns.last().cloned() else {
            return self.rebuild_timeline_sizes();
        };
        if turns.len() != previous_turn_count
            || turn.id != previous_turn_id
            || self.timeline_row_sizes.len() != turns.len()
        {
            return self.refresh_last_timeline_size();
        }
        let Some(current_height) = self
            .timeline_row_sizes
            .last()
            .map(|row_size| f32::from(row_size.height))
        else {
            return self.refresh_last_timeline_size();
        };

        // A text-only append may still change presentation structure, such as
        // commentary transitioning into the final answer or a final message
        // reconciling the streaming row. Keep the current virtual extent for
        // this frame, but let the new rendered structure establish its next
        // intrinsic measurement without an estimated-height detour.
        self.remeasure_timeline_turn(&turn.id);
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        let signature = self.timeline_turn_estimate_signature(&turn, process_expansion);
        self.timeline_estimated_turn_heights
            .insert(turn.id.clone(), (signature, current_height));
        false
    }

    pub(in crate::app) fn refresh_last_timeline_size_incrementally(
        &mut self,
        update: &AgentStreamingCacheUpdate,
    ) -> bool {
        let Some(turn) = self.conversation_turns_cache.last().cloned() else {
            return self.rebuild_timeline_sizes();
        };
        let state = StreamingRowStateCache {
            turn_id: update.turn_id.clone(),
            row_id: update.row_id.clone(),
            body_len: update.body_len,
            body_chars: None,
        };
        let Some(body_len) = streaming_timeline_row_body_len(&turn, &state) else {
            return self.rebuild_timeline_sizes();
        };
        if turn.id != update.turn_id
            || update.body_len < update.previous_body_len
            || body_len != update.body_len
            || self.timeline_row_sizes.len() != self.conversation_turns_cache.len()
        {
            return self.rebuild_timeline_sizes();
        }

        let Some(current_height) = self
            .timeline_row_sizes
            .last()
            .map(|row_size| f32::from(row_size.height))
        else {
            return self.refresh_last_timeline_size();
        };

        // Streaming Markdown is parsed in the background. Keep the virtual row
        // at the height of the document that is actually on screen; predicting
        // from newer source would expand the row before parsing and contract it
        // again when prepaint measures the previous document. The Markdown view
        // will report its new intrinsic height after the parse is applied.
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        let signature = self.timeline_turn_estimate_signature(&turn, process_expansion);
        self.timeline_estimated_turn_heights
            .insert(turn.id.clone(), (signature, current_height));
        false
    }

    pub(in crate::app) fn invalidate_timeline_render_caches(&mut self) {
        self.timeline_item_index.get_mut().invalidate();
        self.timeline_measured_turn_heights.clear();
        self.timeline_measured_turn_layout_signatures.clear();
        self.timeline_settled_turn_measured_fingerprints.clear();
        self.timeline_streaming_shrink_candidates.clear();
        self.timeline_pending_turn_heights.clear();
        self.timeline_estimated_turn_heights.clear();
        self.timeline_turn_layout_signature_cache.clear();
        self.timeline_process_unit_heights.clear();
        self.timeline_process_units_cache.clear();
        self.timeline_group_row_heights.clear();
        // The row table is derived from the measurements just cleared. Drop it
        // so a caller that cannot rebuild immediately still cannot reuse stale
        // heights against a different turn projection; the next render rebuilds
        // from the estimator because the lengths no longer match.
        self.timeline_row_sizes = Rc::new(Vec::new());
        self.timeline_markdown_sources.clear();
        self.timeline_body.folds.clear();
        self.timeline_body.windows.clear();
        self.markdown_text_states.clear();
        self.timeline_reasoning_summaries.clear();
        self.timeline_tool_card_projections.clear();
        self.timeline_activity_projections.clear();
        self.timeline_image_dimensions.clear();
        self.timeline_file_diff_previews.clear();
        self.timeline_file_diff_scrolls.clear();
        self.timeline_turn_file_changes.clear();
        *self.timeline_resolved_ui_surfaces_cache.borrow_mut() = None;
        self.timeline_turn_views.clear();
        self.timeline_elapsed_duration_views.clear();
        self.conversation_turns_cache = Rc::new(Vec::new());
        self.conversation_turns_cache_key = None;
        self.conversation_turns_summary = ConversationTurnsSummary::default();
        self.streaming_row_state = None;
        self.sync_conversation_turns_render_cache();
    }

    pub(in crate::app) fn invalidate_timeline_turn_measurement(&mut self, turn_id: &str) {
        // A disclosure changes geometry without advancing any row revision.
        // Remove nested measurements without estimating every row body.
        if let Some(turn) = self
            .conversation_turns_cache
            .iter()
            .rev()
            .find(|turn| turn.id == turn_id)
            .cloned()
        {
            for row in &turn.process_rows {
                self.timeline_process_unit_heights.remove(&row.id);
                self.timeline_group_row_heights.remove(&row.id);
            }
            for group in timeline_process_activity_groups_for_display(
                &turn,
                self.ui_state.session.enhanced_command_execution_display,
            ) {
                self.timeline_process_unit_heights.remove(&group.id);
            }
        }
        self.timeline_measured_turn_heights.remove(turn_id);
        self.timeline_estimated_turn_heights.remove(turn_id);
        self.timeline_turn_views.remove(turn_id);
        self.clear_timeline_turn_layout(turn_id);
    }

    /// Keep the last rendered geometry as the seed for a content or disclosure
    /// update.
    /// Nested process runs must retain it too: their reserved total is the
    /// outer turn's intrinsic height, so re-estimating a unit would reintroduce
    /// the same scroll jump one level below the turn.
    pub(in crate::app) fn remeasure_timeline_turn(&mut self, turn_id: &str) {
        if let Some(turn) = self
            .conversation_turns_cache
            .iter()
            .rev()
            .find(|turn| turn.id == turn_id)
            .cloned()
        {
            for row in &turn.process_rows {
                if let Some(height) = self.timeline_process_unit_heights.get_mut(&row.id) {
                    height.layout_invalidated = true;
                }
            }
            for group in timeline_process_activity_groups_for_display(
                &turn,
                self.ui_state.session.enhanced_command_execution_display,
            ) {
                if let Some(height) = self.timeline_process_unit_heights.get_mut(&group.id) {
                    height.layout_invalidated = true;
                }
            }
        }
        self.clear_timeline_turn_layout(turn_id);
    }

    /// Release stale layout guards and measurements queued before an update.
    pub(in crate::app) fn clear_timeline_turn_layout(&mut self, turn_id: &str) {
        if let Some(session_id) = self.timeline.session_id.clone()
            && let Some(pending) = self
                .pending_timeline_turn_measurements
                .get_mut(session_id.as_str())
        {
            pending.retain(|_, entry| entry.turn_id != turn_id);
        }
        self.timeline_measured_turn_layout_signatures
            .remove(turn_id);
        self.timeline_settled_turn_measured_fingerprints
            .remove(turn_id);
        self.timeline_streaming_shrink_candidates.remove(turn_id);
        self.timeline_turn_layout_signature_cache.remove(turn_id);
        self.timeline_process_units_cache.remove(turn_id);
        self.timeline_turn_views.remove(turn_id);
        self.timeline_pending_turn_heights
            .retain(|_, (pending_turn_id, _)| pending_turn_id != turn_id);
    }

    /// Height estimation walks every row body, so the result is memoized per
    /// turn and only recomputed when the turn's content or expansion changes.
    pub(in crate::app) fn estimated_timeline_turn_height_cached(
        &mut self,
        turn: &TimelineConversationTurn,
    ) -> f32 {
        let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
        let signature = self.timeline_turn_estimate_signature(turn, process_expansion);
        if let Some((cached_signature, height)) = self.timeline_estimated_turn_heights.get(&turn.id)
            && *cached_signature == signature
        {
            return *height;
        }
        let height = self.estimated_timeline_turn_height_projected(turn, process_expansion);
        self.timeline_estimated_turn_heights
            .insert(turn.id.clone(), (signature, height));
        height
    }

    /// Fingerprint the rendered shape of a turn without including body lengths.
    /// Streaming text can grow every frame, while row projection changes must
    /// invalidate a stale measured virtual-list extent so it can shrink.
    ///
    /// The fingerprint reads every row of the turn, including a substring scan
    /// of each body, and prepaint re-records the same turn on every frame. It
    /// is therefore memoized against [`Self::timeline_turn_shape_key`]: a cheap
    /// digest of the turn-level inputs that change the rendered shape while the
    /// body text keeps streaming.
    pub(in crate::app) fn timeline_turn_layout_signature(
        &mut self,
        turn: &TimelineConversationTurn,
        process_expansion: Option<bool>,
    ) -> u64 {
        let shape_key = self.timeline_turn_shape_key(turn, process_expansion);
        if let Some((cached_key, signature)) =
            self.timeline_turn_layout_signature_cache.get(&turn.id)
            && *cached_key == shape_key
        {
            return *signature;
        }
        let signature = self.timeline_turn_layout_signature_uncached(turn, process_expansion);
        self.timeline_turn_layout_signature_cache
            .insert(turn.id.clone(), (shape_key, signature));
        signature
    }

    /// The turn-level half of [`Self::timeline_turn_layout_signature`].
    ///
    /// Every field here is O(1) to read. Body text and row bodies are
    /// deliberately absent: an append that only grows a row keeps the shape —
    /// and therefore the memoized fingerprint — intact.
    pub(in crate::app) fn timeline_turn_shape_key(
        &self,
        turn: &TimelineConversationTurn,
        process_expansion: Option<bool>,
    ) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.timeline_list_padding_top_px
            .to_bits()
            .hash(&mut hasher);
        let file_changes_present = self
            .timeline_turn_file_changes
            .get(&turn.id)
            .is_some_and(|(_, summary)| !summary.files.is_empty());
        turn.complete.hash(&mut hasher);
        turn.superseded.hash(&mut hasher);
        turn.failed.hash(&mut hasher);
        turn.pending_permission.hash(&mut hasher);
        timeline_turn_process_expanded(turn, process_expansion).hash(&mut hasher);
        turn.user_row.is_some().hash(&mut hasher);
        turn.user_row
            .as_ref()
            .and_then(|row| self.timeline_command_expansion.get(&row.id).copied())
            .hash(&mut hasher);
        turn.live_status
            .as_ref()
            .map(|body| body.is_empty())
            .hash(&mut hasher);
        turn.conclusion_row.is_some().hash(&mut hasher);
        turn.runtime_attribution.is_some().hash(&mut hasher);
        file_changes_present.hash(&mut hasher);
        (file_changes_present
            && self
                .timeline_file_changes_expansion
                .get(&turn.id)
                .copied()
                .unwrap_or(false))
        .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_display_mode
            .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_expanded_by_default
            .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_expansion_mode
            .hash(&mut hasher);
        self.reasoning_expansion
            .get(&format!("reasoning-live:{}", turn.id))
            .copied()
            .hash(&mut hasher);
        self.ui_state
            .session
            .enhanced_command_execution_display
            .hash(&mut hasher);
        self.ui_state
            .session
            .enhanced_file_operation_display
            .hash(&mut hasher);
        self.ui_state
            .session
            .auto_collapse_tool_calls
            .hash(&mut hasher);
        turn.process_rows.len().hash(&mut hasher);
        // A thought that is still arriving draws its window without being
        // opened, so the trailing row's streaming flag is part of the turn's
        // shape now. Only the trailing row can flip it, which keeps this O(1)
        // like the rest of the key.
        turn.process_rows
            .last()
            .map(|row| row.streaming)
            .hash(&mut hasher);
        turn.process_activity_groups.len().hash(&mut hasher);
        turn.process_activity_groups_with_commands
            .len()
            .hash(&mut hasher);
        turn.process_activity_groups_with_file_operations
            .len()
            .hash(&mut hasher);
        turn.process_activity_groups_with_commands_and_file_operations
            .len()
            .hash(&mut hasher);
        // Subagent cards draw rows that are not process rows. Opening one, or
        // a nested row landing under it, changes the turn's shape.
        self.hash_timeline_subagent_shape(turn, &mut hasher);
        hasher.finish()
    }

    pub(in crate::app) fn timeline_turn_layout_signature_uncached(
        &self,
        turn: &TimelineConversationTurn,
        process_expansion: Option<bool>,
    ) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.timeline_list_padding_top_px
            .to_bits()
            .hash(&mut hasher);
        let process_expanded = timeline_turn_process_expanded(turn, process_expansion);
        let conclusion_visible = timeline_turn_conclusion_row(turn).is_some();
        let file_changes_present = self
            .timeline_turn_file_changes
            .get(&turn.id)
            .is_some_and(|(_, summary)| !summary.files.is_empty());

        turn.complete.hash(&mut hasher);
        turn.superseded.hash(&mut hasher);
        turn.failed.hash(&mut hasher);
        turn.pending_permission.hash(&mut hasher);
        process_expanded.hash(&mut hasher);
        turn.user_row.is_some().hash(&mut hasher);
        turn.live_status
            .as_ref()
            .map(|body| body.is_empty())
            .hash(&mut hasher);
        turn.conclusion_row.is_some().hash(&mut hasher);
        conclusion_visible.hash(&mut hasher);
        turn.runtime_attribution.is_some().hash(&mut hasher);
        file_changes_present.hash(&mut hasher);
        (file_changes_present
            && self
                .timeline_file_changes_expansion
                .get(&turn.id)
                .copied()
                .unwrap_or(false))
        .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_display_mode
            .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_expanded_by_default
            .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_expansion_mode
            .hash(&mut hasher);
        self.reasoning_expansion
            .get(&format!("reasoning-live:{}", turn.id))
            .copied()
            .hash(&mut hasher);
        self.ui_state
            .session
            .enhanced_command_execution_display
            .hash(&mut hasher);
        self.ui_state
            .session
            .enhanced_file_operation_display
            .hash(&mut hasher);
        self.ui_state
            .session
            .auto_collapse_tool_calls
            .hash(&mut hasher);

        turn.process_rows.len().hash(&mut hasher);
        {
            let mut hash_row_shape = |row: &TimelineRow| {
                row.id.hash(&mut hasher);
                std::mem::discriminant(&row.kind).hash(&mut hasher);
                row.turn_id.is_some().hash(&mut hasher);
                row.conclusion.hash(&mut hasher);
                row.streaming.hash(&mut hasher);
                row.collapsible.hash(&mut hasher);
                row.pending_permission.hash(&mut hasher);
                row.failed.hash(&mut hasher);
                row.turn_failed.hash(&mut hasher);
                row.turn_pending_permission.hash(&mut hasher);
                row.file_path.is_some().hash(&mut hasher);
                row.runtime_attribution.is_some().hash(&mut hasher);
                row.body.is_empty().hash(&mut hasher);
                row.body.contains("](").hash(&mut hasher);
                row.title.is_empty().hash(&mut hasher);
                row.title.len().hash(&mut hasher);
                row.title.contains('\n').hash(&mut hasher);
                self.reasoning_expansion
                    .get(&row.id)
                    .copied()
                    .hash(&mut hasher);
                self.timeline_command_expansion
                    .get(&row.id)
                    .copied()
                    .hash(&mut hasher);
                self.inline_user_message_edit
                    .as_ref()
                    .is_some_and(|edit| edit.matches(&row.id, self.selected_session_id.as_ref()))
                    .hash(&mut hasher);
            };

            if let Some(row) = turn.user_row.as_ref() {
                hash_row_shape(row);
            }
            for row in &turn.process_rows {
                hash_row_shape(row);
            }
            if let Some(row) = turn.conclusion_row.as_ref() {
                hash_row_shape(row);
            }
        }

        for pair in turn.process_rows.windows(2) {
            self.command_permission_rows_are_linked(&pair[0], &pair[1])
                .hash(&mut hasher);
        }
        self.hash_timeline_subagent_launches(turn, &mut hasher);
        self.hash_timeline_subagent_shape(turn, &mut hasher);

        {
            let mut hash_groups = |groups: &[TimelineProcessActivityGroup]| {
                groups.len().hash(&mut hasher);
                for group in groups {
                    group.id.hash(&mut hasher);
                    group.start_row.hash(&mut hasher);
                    group.end_row.hash(&mut hasher);
                    timeline_activity::group_open(
                        turn,
                        group,
                        self.timeline_command_expansion.get(&group.id).copied(),
                        self.ui_state.session.auto_collapse_tool_calls,
                    )
                    .hash(&mut hasher);
                }
            };
            hash_groups(&turn.process_activity_groups);
            hash_groups(&turn.process_activity_groups_with_commands);
            hash_groups(&turn.process_activity_groups_with_file_operations);
            hash_groups(&turn.process_activity_groups_with_commands_and_file_operations);
        }

        hasher.finish()
    }

    /// Cheap fingerprint of every input the height estimate reads, computed in
    /// row count rather than body length.
    pub(in crate::app) fn timeline_turn_estimate_signature(
        &self,
        turn: &TimelineConversationTurn,
        process_expansion: Option<bool>,
    ) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.timeline_list_padding_top_px
            .to_bits()
            .hash(&mut hasher);
        turn.complete.hash(&mut hasher);
        turn.superseded.hash(&mut hasher);
        process_expansion.hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_display_mode
            .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_expanded_by_default
            .hash(&mut hasher);
        self.ui_state
            .session
            .reasoning_expansion_mode
            .hash(&mut hasher);
        self.reasoning_expansion
            .get(&format!("reasoning-live:{}", turn.id))
            .copied()
            .hash(&mut hasher);
        self.timeline_file_changes_expansion
            .get(&turn.id)
            .copied()
            .hash(&mut hasher);
        self.ui_state
            .session
            .enhanced_command_execution_display
            .hash(&mut hasher);
        self.ui_state
            .session
            .enhanced_file_operation_display
            .hash(&mut hasher);
        self.ui_state
            .session
            .auto_collapse_tool_calls
            .hash(&mut hasher);
        // The estimate wraps its row bodies against the pane the timeline last
        // painted into, so a memoized estimate stops being valid the moment
        // that box changes.
        self.estimated_timeline_chars_per_line().hash(&mut hasher);
        for row in turn
            .user_row
            .iter()
            .chain(turn.process_rows.iter())
            .chain(turn.conclusion_row.iter())
        {
            row.id.hash(&mut hasher);
            std::mem::discriminant(&row.kind).hash(&mut hasher);
            row.last_sequence.hash(&mut hasher);
            row.body.len().hash(&mut hasher);
            row.title.len().hash(&mut hasher);
            row.pending_permission.hash(&mut hasher);
            row.failed.hash(&mut hasher);
            row.streaming.hash(&mut hasher);
            row.file_path.is_some().hash(&mut hasher);
            self.reasoning_expansion
                .get(&row.id)
                .copied()
                .hash(&mut hasher);
            self.timeline_command_expansion
                .get(&row.id)
                .copied()
                .hash(&mut hasher);
            self.inline_user_message_edit
                .as_ref()
                .is_some_and(|edit| edit.matches(&row.id, self.selected_session_id.as_ref()))
                .hash(&mut hasher);
            if row.kind == TimelineRowKind::UiSurface
                && let Some(surface_id) = row.id.strip_prefix("ui-surface:")
            {
                self.ui_surface_measured_heights
                    .get(surface_id)
                    .copied()
                    .hash(&mut hasher);
                self.ui_surface_forms
                    .get(surface_id)
                    .map(|form| (form.expanded_after_settled, form.show_raw_json))
                    .hash(&mut hasher);
            }
        }
        for group in &turn.process_activity_groups {
            group.id.hash(&mut hasher);
            group.start_row.hash(&mut hasher);
            group.end_row.hash(&mut hasher);
            self.timeline_command_expansion
                .get(&group.id)
                .copied()
                .hash(&mut hasher);
        }
        for group in &turn.process_activity_groups_with_commands {
            group.id.hash(&mut hasher);
            group.start_row.hash(&mut hasher);
            group.end_row.hash(&mut hasher);
            self.timeline_command_expansion
                .get(&group.id)
                .copied()
                .hash(&mut hasher);
        }
        for group in &turn.process_activity_groups_with_file_operations {
            group.id.hash(&mut hasher);
            group.start_row.hash(&mut hasher);
            group.end_row.hash(&mut hasher);
            self.timeline_command_expansion
                .get(&group.id)
                .copied()
                .hash(&mut hasher);
        }
        for group in &turn.process_activity_groups_with_commands_and_file_operations {
            group.id.hash(&mut hasher);
            group.start_row.hash(&mut hasher);
            group.end_row.hash(&mut hasher);
            self.timeline_command_expansion
                .get(&group.id)
                .copied()
                .hash(&mut hasher);
        }
        hasher.finish()
    }
}
