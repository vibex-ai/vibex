use super::*;

fn route_source() -> RuntimeAuthSourceSummary {
    RuntimeAuthSourceSummary {
        source: RuntimeAuthSource::model_route(vibex_core::ModelRouteId::new()),
        auth_source_revision: 0,
        agent_id: AgentId::parse("codex").unwrap(),
        label: "Standard".to_string(),
        kind: RuntimeAuthSourceKind::ModelRoute,
        availability: RuntimeAuthSourceAvailability::Available,
        account_hint: None,
        model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Unknown,
        supported_actions: Vec::new(),
    }
}

/// Dragging a route group on the Agent page moves its heading here.
///
/// Providers keep their band ahead of route groups; only the route-group
/// band follows the saved drag order. A group with no saved index keeps
/// the name order, so a newly bound group arrives at the bottom.
#[test]
fn route_group_drag_order_reorders_only_route_headings() {
    let agent_id = AgentId::parse("codex").unwrap();
    let source = |route_id: vibex_core::ModelRouteId, label: &str| RuntimeAuthSourceSummary {
        source: RuntimeAuthSource::model_route(route_id),
        auth_source_revision: 0,
        agent_id: agent_id.clone(),
        label: label.to_string(),
        kind: RuntimeAuthSourceKind::ModelRoute,
        availability: RuntimeAuthSourceAvailability::Available,
        account_hint: None,
        model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Unknown,
        supported_actions: Vec::new(),
    };
    let group = |source: RuntimeAuthSourceSummary| RuntimeProviderGroup {
        agent_id: source.agent_id.clone(),
        source,
        source_label: String::new(),
        status: String::new(),
        can_authenticate: false,
        choices: Vec::new(),
    };
    let provider = group(RuntimeAuthSourceSummary {
        source: RuntimeAuthSource::provider_profile(vibex_core::ProviderProfileId::new()),
        auth_source_revision: 0,
        agent_id: agent_id.clone(),
        label: "Vibex Gateway".to_string(),
        kind: RuntimeAuthSourceKind::ProviderProfile,
        availability: RuntimeAuthSourceAvailability::Available,
        account_hint: None,
        model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Unknown,
        supported_actions: Vec::new(),
    });
    let alpha_id = vibex_core::ModelRouteId::new();
    let zulu_id = vibex_core::ModelRouteId::new();
    let mut groups = [
        provider,
        group(source(alpha_id.clone(), "Alpha")),
        group(source(zulu_id.clone(), "Zulu")),
        group(source(vibex_core::ModelRouteId::new(), "Unplaced")),
    ];
    let order = BTreeMap::from([
        (format!("{agent_id}:{}", zulu_id.as_str()), 0),
        (format!("{agent_id}:{}", alpha_id.as_str()), 1),
    ]);

    groups.sort_by_key(|group| runtime_provider_group_sort_key(group, &order));

    let labels = groups
        .iter()
        .map(|group| group.source.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(labels, ["Vibex Gateway", "Zulu", "Alpha", "Unplaced"]);
}

/// A route's subtitle says how many sources back it.
#[test]
fn a_route_subtitle_names_its_source_count() {
    let label = runtime_auth_source_status_label(&route_source(), 2, 3);
    assert!(label.contains('3'), "{label}");
    assert!(label.contains("sources"), "{label}");
}

/// A single-source route never claims a shape, only what it holds.
///
/// Whether the route reaches the gateway directly or through a one-member
/// group is a transport detail. Calling a gateway group "Direct" was simply
/// wrong, and saying "1 sources" is noise, so the row carries the same model
/// count every other source does.
#[test]
fn a_single_source_route_reads_as_its_model_count() {
    let label = runtime_auth_source_status_label(&route_source(), 1, 1);
    assert_eq!(label, runtime_model_count_label(1));
    for word in ["Direct", "直连", "直連", "sources", "来源", "來源"] {
        assert!(!label.contains(word), "{word} leaked into {label}");
    }
}

/// A Provider keeps the plain model count.
#[test]
fn a_provider_subtitle_is_just_the_model_count() {
    let source = RuntimeAuthSourceSummary {
        source: RuntimeAuthSource::provider_profile(vibex_core::ProviderProfileId::new()),
        auth_source_revision: 1,
        agent_id: AgentId::parse("codex").unwrap(),
        label: "DeepSeek".to_string(),
        kind: RuntimeAuthSourceKind::ProviderProfile,
        availability: RuntimeAuthSourceAvailability::Available,
        account_hint: None,
        model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Unknown,
        supported_actions: Vec::new(),
    };
    assert_eq!(runtime_auth_source_status_label(&source, 4, 1), "4 models");
}

/// Provider and route groups are accordion items whose open state the
/// workbench owns, so a fold survives a re-render and a search can force
/// every matching group open.
#[test]
fn provider_groups_are_controlled_accordion_items() {
    let source = crate::app::app_source();
    let grouped = source
        .split_once("    fn render_provider_model_groups(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("grouped provider/model renderer should remain inspectable");
    assert!(
        grouped.contains("Accordion::new(format!(\"{menu_prefix}-runtime-provider-accordion\"))")
    );
    assert!(grouped.contains(".multiple(true)"));
    assert!(grouped.contains(".bordered(false)"));
    assert!(grouped.contains(".on_toggle_click(move |open_indices"));
    assert!(grouped.contains("runtime_provider_collapsed_groups"));
    assert!(
        grouped.contains("let open = !direct && (searching || !collapsed.contains(&group_key));")
    );
    assert!(grouped.contains("runtime_provider_group_key(group)"));
}

/// A route group is one row, not a folder over one model.
///
/// Its name is the model an Agent asks for, so unfolding it to show a
/// single identical label is noise. The heading is drawn as the row and the
/// accordion item is inert; a click on it picks the group.
#[test]
fn route_groups_are_directly_selectable_rows() {
    let source = crate::app::app_source();
    let grouped = source
        .split_once("    fn render_provider_model_groups(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("grouped provider/model renderer should remain inspectable");
    assert!(
        grouped.contains("let direct = group.source.kind == RuntimeAuthSourceKind::ModelRoute;")
    );
    assert!(grouped.contains("if direct {"));
    assert!(grouped.contains(".disabled(true)"));
    assert!(grouped.contains(".open(false)"));
    assert!(grouped.contains("choose_new_session_runtime("));
    assert!(grouped.contains("choose_runtime_selection("));
    // The fold bookkeeping must not remember a closed row it never folds.
    assert!(grouped.contains("!route_keys.contains(*key)"));
    // Keyboard stepping still reaches a row that never opens.
    let nav = source
        .split_once("    fn handle_runtime_provider_model_nav(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_agent_chip("))
        .map(|(body, _)| body)
        .expect("runtime provider navigation should remain inspectable");
    assert!(nav.contains("RuntimeAuthSourceKind::ModelRoute"));
}

/// A star belongs to one Agent + source + model triple, and Provider
/// headings follow the same frequency counts as their models.
#[test]
fn favorites_and_frequency_are_scoped_to_one_source() {
    let agent_id = AgentId::parse("codex").unwrap();
    let profile_a = vibex_core::ProviderProfileId::new();
    let profile_b = vibex_core::ProviderProfileId::new();
    let source_a = RuntimeAuthSource::provider_profile(profile_a.clone());
    let source_b = RuntimeAuthSource::provider_profile(profile_b.clone());
    let summary = |source: RuntimeAuthSource, label: &str| RuntimeAuthSourceSummary {
        source,
        auth_source_revision: 1,
        agent_id: agent_id.clone(),
        label: label.to_string(),
        kind: RuntimeAuthSourceKind::ProviderProfile,
        availability: RuntimeAuthSourceAvailability::Available,
        account_hint: None,
        model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Available,
        supported_actions: Vec::new(),
    };
    let option = |profile_id: vibex_core::ProviderProfileId, label: &str| SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(agent_id.clone(), profile_id, "shared-model"),
        agent_label: "Codex".to_string(),
        auth_source_label: label.to_string(),
        model_label: "Shared".to_string(),
        reasoning_efforts: Vec::new(),
        modes: Vec::new(),
        features: Vec::new(),
        availability: vibex_core::RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: vec![
            summary(source_a.clone(), "Alpha"),
            summary(source_b.clone(), "Beta"),
        ],
        options: vec![
            option(profile_a.clone(), "Alpha"),
            option(profile_b.clone(), "Beta"),
        ],
    };
    let favorites = vec![RuntimeModelFavorite::new(
        agent_id.clone(),
        source_a.clone(),
        "model:shared-model",
    )];
    let usage = BTreeMap::from([
        (
            vibex_desktop_model::runtime_selection_usage_key(&catalog.options[0].selection),
            1,
        ),
        (
            vibex_desktop_model::runtime_selection_usage_key(&catalog.options[1].selection),
            5,
        ),
    ]);
    let groups = runtime_provider_groups_for_query(
        &catalog,
        std::slice::from_ref(&agent_id),
        "",
        false,
        &favorites,
        None,
        &[],
        &usage,
        &BTreeMap::new(),
    );
    assert_eq!(
        groups
            .iter()
            .map(|group| group.source.label.as_str())
            .collect::<Vec<_>>(),
        ["Beta", "Alpha"],
        "the more frequently used Provider leads"
    );

    let starred = runtime_provider_groups_for_query(
        &catalog,
        std::slice::from_ref(&agent_id),
        "",
        true,
        &favorites,
        None,
        &[],
        &usage,
        &BTreeMap::new(),
    );
    assert_eq!(starred.len(), 1);
    assert_eq!(starred[0].source.label, "Alpha");
    assert_eq!(starred[0].choices.len(), 1);

    let other_favorite = vec![RuntimeModelFavorite::new(
        agent_id.clone(),
        source_b,
        "model:shared-model",
    )];
    let starred = runtime_provider_groups_for_query(
        &catalog,
        &[agent_id],
        "",
        true,
        &other_favorite,
        None,
        &[],
        &usage,
        &BTreeMap::new(),
    );
    assert_eq!(starred.len(), 1);
    assert_eq!(starred[0].source.label, "Beta");
}

/// A group's models are filed under the group, not under the gateway.
///
/// The catalog used to leave a group's option under the gateway Profile, so
/// the picker drew the gateway (naming the raw `group/<route>/<model>` id)
/// and, beside it, an empty row for the route. Now the option belongs to the
/// route, the gateway Profile has no models left, and the empty gateway row
/// is filtered out — one group, named the way its owner named it.
#[test]
fn a_gateway_with_only_group_models_leaves_one_group_in_the_picker() {
    let group_id = vibex_core::ModelRouteId::new();
    let agent_id = AgentId::parse("codex").unwrap();
    let profile_id = vibex_core::ProviderProfileId::new();
    let group_model = format!("group/{}/deepseek-chat", group_id.as_str());

    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: vec![vibex_core::RuntimeAgentSummary {
            agent_id: agent_id.clone(),
            label: "Codex".to_string(),
        }],
        auth_sources: vec![
            RuntimeAuthSourceSummary {
                source: RuntimeAuthSource::provider_profile(profile_id.clone()),
                auth_source_revision: 1,
                agent_id: agent_id.clone(),
                label: "Vibex Gateway".to_string(),
                kind: RuntimeAuthSourceKind::ProviderProfile,
                availability: RuntimeAuthSourceAvailability::Available,
                account_hint: None,
                model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Unknown,
                supported_actions: Vec::new(),
            },
            RuntimeAuthSourceSummary {
                source: RuntimeAuthSource::model_route(group_id.clone()),
                auth_source_revision: 0,
                agent_id: agent_id.clone(),
                label: "Team".to_string(),
                kind: RuntimeAuthSourceKind::ModelRoute,
                availability: RuntimeAuthSourceAvailability::Available,
                account_hint: None,
                model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Unknown,
                supported_actions: Vec::new(),
            },
        ],
        options: vec![SessionRuntimeOption {
            selection: {
                let mut selection =
                    SessionRuntimeSelection::model_route(agent_id.clone(), group_id.clone());
                selection.model = vibex_core::RuntimeModelSelection::explicit(group_model.clone());
                selection
            },
            agent_label: "Codex".to_string(),
            auth_source_label: "Team".to_string(),
            model_label: "deepseek-chat".to_string(),
            reasoning_efforts: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
            availability: vibex_core::RuntimeOptionAvailability::Available,
            member_count: 2,
            auto_routes: true,
        }],
    };

    let groups = runtime_provider_groups_for_query(
        &catalog,
        &[agent_id],
        "",
        false,
        &[],
        None,
        &[],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(
        groups.len(),
        1,
        "the empty gateway row must be filtered out: {:?}",
        groups
            .iter()
            .map(|group| group.source_label.clone())
            .collect::<Vec<_>>()
    );
    let group = &groups[0];
    assert_eq!(group.source_label, "Team");
    assert_eq!(
        group.status,
        runtime_route_subtitle(2, 1),
        "the row reports the group's sources and model count"
    );
    assert_eq!(group.choices.len(), 1);
    assert_eq!(
        group.choices[0].label, "deepseek-chat",
        "the model is named, not its storage id"
    );
}

#[test]
fn session_context_quotes_each_line_and_keeps_blank_lines() {
    assert_eq!(context_menu_blockquote("one\n\ntwo\n"), "> one\n>\n> two");
    assert_eq!(context_menu_blockquote("   \n"), "");
}

#[test]
fn session_context_find_query_takes_the_first_useful_line() {
    assert_eq!(selection_find_query("\n\n  hello  \nworld"), "hello");
    let long = "x".repeat(200);
    assert_eq!(selection_find_query(&long).chars().count(), 120);
}

#[test]
fn session_context_links_must_be_one_external_url() {
    assert!(single_external_url(" https://example.com/a ").is_some());
    assert_eq!(
        single_external_url("https://example.com/a https://example.com/b"),
        None,
    );
    assert_eq!(single_external_url("javascript:alert(1)"), None);
}

#[test]
fn session_context_markdown_surfaces_match_their_row_only() {
    let prefixes = vec!["markdown:row".to_string()];
    assert!(markdown_surface_matches("markdown:row", &prefixes));
    assert!(markdown_surface_matches("markdown:row:0", &prefixes));
    assert!(!markdown_surface_matches("markdown:row-extra", &prefixes));
    assert!(!markdown_surface_matches("markdown:other", &prefixes));
}

/// The child Agent rail renders another session's transcript through the
/// same row renderers as the focused timeline, so its row menus must not
/// fork, stop, fold or act on the borrowed view. They stay copy and quote.
#[test]
fn session_context_child_agent_rail_menus_stay_copy_only() {
    let source = crate::app::app_source();

    let agent_menu = source
        .split_once("    fn build_agent_message_context_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn activity_copy_item("))
        .map(|(body, _)| body)
        .expect("the Agent message menu should remain inspectable");
    assert!(agent_menu.contains("context.child_session.is_none()"));
    assert!(agent_menu.contains("ClipboardItem::new_string(copy_body"));

    let user_menu = source
        .split_once("    fn build_user_message_context_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_agent_message_context_menu("))
        .map(|(body, _)| body)
        .expect("the user message menu should remain inspectable");
    assert!(user_menu.contains("user_message_clipboard_item_with_mentions("));

    let turn = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_turn_file_changes_card("))
        .map(|(body, _)| body)
        .expect("the turn renderer should remain inspectable");
    assert!(turn.contains(
        "if self.rendering_child_agent_timeline() {\n            return content.into_any_element();\n        }\n        content\n            .context_menu("
    ));

    let row = source
        .split_once("    fn render_timeline_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn highlight_session_search_rows("))
        .map(|(body, _)| body)
        .expect("the row renderer should remain inspectable");
    assert!(row.contains(
        "let element = if self.rendering_child_agent_timeline()\n            || matches!("
    ));
}

struct NewSessionAgentBarScrollProbe {
    agents: Vec<AgentId>,
    selected: Option<AgentId>,
    revealed: Option<(AgentId, usize)>,
    scroll: ScrollHandle,
    active_drag: bool,
}

impl Render for NewSessionAgentBarScrollProbe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let selected_agent_tab = self.selected.as_ref().and_then(|selected_id| {
            self.agents
                .iter()
                .position(|agent| agent == selected_id)
                .map(|index| (selected_id.clone(), index))
        });
        reveal_new_session_agent_tab(
            &mut self.revealed,
            &self.scroll,
            selected_agent_tab,
            self.active_drag,
        );

        div().w(px(240.0)).h(px(56.0)).child(
            h_flex()
                .id("probe-new-session-agent-tabs")
                .w_full()
                .h_full()
                .gap_1()
                .overflow_x_scroll()
                .track_scroll(&self.scroll)
                .children(self.agents.iter().enumerate().map(|(index, _)| {
                    div()
                        .id(("probe-agent-tab", index))
                        .w(px(90.0))
                        .h_full()
                        .flex_shrink_0()
                })),
        )
    }
}

#[gpui::test]
fn new_session_agent_bar_scrolls_selected_tab_into_view_without_fighting_manual_scroll(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let agents = (0..10)
        .map(|index| AgentId::parse(format!("agent-{index}")).expect("valid test agent id"))
        .collect::<Vec<_>>();
    let scroll = ScrollHandle::new();
    let (view, cx) = cx.add_window_view({
        let agents = agents.clone();
        let scroll = scroll.clone();
        move |_, _| NewSessionAgentBarScrollProbe {
            selected: Some(agents[8].clone()),
            agents,
            revealed: None,
            scroll,
            active_drag: false,
        }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });

    let viewport = scroll.bounds();
    let tab8 = scroll
        .bounds_for_item(8)
        .expect("the selected tab should have measured bounds");
    let tab8_visible_left = tab8.left() + scroll.offset().x;
    let tab8_visible_right = tab8.right() + scroll.offset().x;
    assert!(
        scroll.offset().x < px(0.0),
        "entering with an off-screen right Agent should scroll the strip left"
    );
    assert!(
        tab8_visible_left >= viewport.left() && tab8_visible_right <= viewport.right(),
        "selected tab 8 visible span ({tab8_visible_left:?}..={tab8_visible_right:?}) should sit inside the viewport ({viewport:?})"
    );

    // Manually scrolling away must not be overridden on subsequent redraws.
    scroll.set_offset(point(px(0.0), px(0.0)));
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
    assert_eq!(
        scroll.offset().x,
        px(0.0),
        "subsequent redraws must respect manual horizontal scroll"
    );

    // Returning to the new-session view clears the revealed marker and brings
    // the selected tab back into view.
    cx.update(|window, cx| {
        view.update(cx, |probe, _| probe.revealed = None);
        window.refresh();
        let _ = window.draw(cx);
    });
    let tab8_after_return = scroll
        .bounds_for_item(8)
        .expect("the selected tab should remain measurable after returning");
    let tab8_return_left = tab8_after_return.left() + scroll.offset().x;
    let tab8_return_right = tab8_after_return.right() + scroll.offset().x;
    assert!(
        scroll.offset().x < px(0.0)
            && tab8_return_left >= viewport.left()
            && tab8_return_right <= viewport.right(),
        "returning to the home screen should reveal the selected tab again"
    );

    // During a drag reorder, recording the moved index must not yank the scroll offset.
    let offset_before_drag = scroll.offset().x;
    cx.update(|window, cx| {
        view.update(cx, |probe, _| {
            probe.active_drag = true;
            probe.agents.swap(0, 8);
        });
        window.refresh();
        let _ = window.draw(cx);
    });
    assert_eq!(
        scroll.offset().x,
        offset_before_drag,
        "an active drag must not trigger programmatic scroll"
    );

    // Switching to a tab off the left edge scrolls back to reveal it.
    cx.update(|window, cx| {
        view.update(cx, |probe, _| {
            probe.active_drag = false;
            probe.agents.swap(0, 8);
            probe.selected = Some(probe.agents[0].clone());
        });
        window.refresh();
        let _ = window.draw(cx);
    });
    assert_eq!(
        scroll.offset().x,
        px(0.0),
        "selecting the first tab should scroll back to the left edge"
    );
}

#[test]
fn new_session_agent_bar_tracks_scroll_and_reveals_selected_agent() {
    let source = crate::app::app_source();

    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("render_new_session_panel should remain inspectable");
    assert!(
        panel.contains("reveal_new_session_agent_tab("),
        "render_new_session_panel should invoke reveal_new_session_agent_tab"
    );
    assert!(
        panel.contains(".track_scroll(&self.new_session_agent_tabs_scroll)"),
        "new-session-agent-tabs must attach new_session_agent_tabs_scroll"
    );

    for (label, start, end) in [
        (
            "open_new_session",
            "    fn open_new_session(",
            "\n    fn clear_submitted_new_session_draft(",
        ),
        (
            "apply_new_session_agent",
            "    fn apply_new_session_agent(",
            "\n    fn begin_new_session_logo_swap(",
        ),
        (
            "set_agent_sort_strategy",
            "    fn set_agent_sort_strategy(",
            "\n    fn sync_management_agent_ordering(",
        ),
    ] {
        let body = source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{label} should remain inspectable"));
        assert!(
            body.contains("self.new_session_agent_tabs_revealed = None;"),
            "{label} should clear new_session_agent_tabs_revealed so the next frame re-reveals the selected tab"
        );
    }
}

#[test]
fn new_session_empty_agents_shows_loading_or_add_agent_without_onboarding_card() {
    let source = crate::app::app_source();

    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("render_new_session_panel should remain inspectable");
    assert!(
        !panel.contains("render_zero_agent_onboarding"),
        "new-session home page must not render the zero-agent onboarding card"
    );
    assert!(
        panel.contains("new-session-agents-loading"),
        "new-session agent bar must show a quiet loading state while agent choices are loading or switching runtimes"
    );
    assert!(
        panel.contains("new-session-add-agent")
            && panel.contains("open_management_and_discover_agents"),
        "new-session agent bar must offer an Add Agent button when loaded with zero agents"
    );
}

#[test]
fn new_session_missing_adapter_offers_install_guidance_and_allows_terminal_fallback() {
    let claude_def = vibex_core::builtin_agent_definitions()
        .into_iter()
        .find(|def| def.id.as_str() == "claude")
        .expect("claude builtin");
    let mut claude = AgentSnapshotEntry::from_definition(&claude_def, None, None);
    claude.added = true;
    claude.enabled = true;
    claude.installed = true;
    claude.install_status = vibex_core::AgentInstallStatus::Installed;
    claude.runtime_status = vibex_core::AgentRuntimeStatus::Unavailable;
    claude.resolved_origin = Some(vibex_core::ResolvedAgentProgramOrigin::Unavailable {
        reason: "Found Claude Code CLI at /opt/homebrew/bin/claude, but its ACP adapter is not installed yet".to_string(),
    });

    assert!(is_new_session_agent_missing_managed_runtime(&claude));
    assert_eq!(
        new_session_agent_missing_runtime_action_label(&claude, vibex_ui::locale::Locale::En),
        "Install Adapter"
    );
    let notice = new_session_agent_missing_runtime_notice(&claude);
    assert!(notice.contains("Claude Code"));

    // Once download starts, it transitions to the downloading state instead.
    claude.managed_install.status = AgentManagedInstallStatus::Installing;
    assert!(!is_new_session_agent_missing_managed_runtime(&claude));
    assert!(is_new_session_agent_downloading(&claude));

    // Once the managed adapter is installed, it is no longer missing a runtime.
    claude.managed_install.status = AgentManagedInstallStatus::Installed;
    claude.managed_install.installed_version = Some("0.118.1".to_string());
    claude.runtime_status = vibex_core::AgentRuntimeStatus::Ready;
    claude.resolved_origin = Some(
        vibex_core::ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
            cli_path: "/opt/homebrew/bin/claude".to_string(),
            cli_version: Some("2.1.0".to_string()),
            cli_install_method: vibex_core::CliInstallMethod::Homebrew,
            adapter_path: "/vibex/claude-agent-acp".to_string(),
            adapter_version: Some("0.118.1".to_string()),
        },
    );
    assert!(!is_new_session_agent_missing_managed_runtime(&claude));

    let source = crate::app::app_source();
    let readiness = source
        .split_once("    fn render_new_session_readiness_indicator(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management_and_discover_agents("))
        .map(|(body, _)| body)
        .expect("readiness indicator should remain inspectable");
    assert!(readiness.contains("is_new_session_agent_missing_managed_runtime"));
    assert!(readiness.contains("install_new_session_managed_agent"));

    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("submit_new_session should remain inspectable");
    assert!(submit.contains("is_new_session_agent_missing_managed_runtime(&agent)"));
    assert!(submit.contains("self.submit_new_terminal_session(&agent.id, window, cx);"));
}

#[test]
fn archived_folder_and_group_context_menu_and_page_contracts() {
    let source = crate::app::app_source();

    let folder_menu = source
        .split_once("    fn build_sidebar_folder_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_group_menu("))
        .map(|(body, _)| body)
        .expect("build_sidebar_folder_menu should remain inspectable");
    assert!(folder_menu.contains("\"Archive Folder\""));
    assert!(folder_menu.contains("archive_sidebar_folder("));
    assert!(folder_menu.contains(".when(has_project_scope,"));

    let group_menu = source
        .split_once("    fn build_sidebar_group_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("build_sidebar_group_menu should remain inspectable");
    assert!(group_menu.contains("\"Archive group and its sessions\""));
    assert!(group_menu.contains("archive_session_group("));

    let undo_toast = source
        .split_once("    fn present_archive_undo_notice(")
        .and_then(|(_, tail)| tail.split_once("\n    fn present_"))
        .or_else(|| {
            source
                .split_once("    fn present_archive_undo_notice(")
                .and_then(|(_, tail)| tail.split_once("\n\n"))
        })
        .map(|(body, _)| body)
        .expect("present_archive_undo_notice should remain inspectable");
    assert!(undo_toast.contains("hint_notification("));
    assert!(undo_toast.contains("hint_layer::push("));
    assert!(undo_toast.contains(".action("));
    assert!(undo_toast.contains("undo_archive_target("));

    let workspace_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs");
    assert!(workspace_ui.contains("archived_project_filter"));
    assert!(workspace_ui.contains("archived_sort"));
    assert!(workspace_ui.contains("RestoreSelectedArchived"));
    assert!(workspace_ui.contains("ArchivedConfirmDeleteSelected"));
    assert!(workspace_ui.contains("LoadMoreArchived"));
    assert!(workspace_ui.contains("OpenArchivedSessionPreview"));
    assert!(workspace_ui.contains("fn render_archived_folder_tree("));
    assert!(workspace_ui.contains("fn render_archived_group_tree("));
    assert!(workspace_ui.contains("fn render_archived_session_row("));
    assert!(source.contains("SettingsCommand::LoadMoreArchived"));
    assert!(source.contains("SettingsCommand::OpenArchivedSessionPreview"));
}

#[test]
fn archived_helpers_format_counts_and_filter_queries() {
    let folder_msg = archive_undo_notice_message(&ArchiveUndoTarget::Folder {
        folder_id: "folder-1".into(),
        name: "Sprint 4".into(),
        session_count: 3,
    });
    assert!(folder_msg.contains("Sprint 4"));
    assert!(folder_msg.contains("3"));

    let group_msg = archive_undo_notice_message(&ArchiveUndoTarget::Group {
        group_id: "group-1".into(),
        name: "Review".into(),
        session_count: 2,
    });
    assert!(group_msg.contains("Review"));
    assert!(group_msg.contains("2"));

    // The notice names the count and never the session's title: a toast
    // that quotes what was just archived keeps showing the content the
    // reader chose to put away.
    let single_session_msg = archive_undo_notice_message(&ArchiveUndoTarget::Sessions {
        session_ids: vec![VibexSessionId::parse("session_archive_helper_1").unwrap()],
    });
    assert!(
        !single_session_msg.contains("Fix parser"),
        "an archived session's title must not appear in its notice: {single_session_msg}"
    );
    assert!(single_session_msg.contains('1'));
    assert!(single_session_msg.contains('会') || single_session_msg.contains("session"));

    let loaded_partial = archived_session_loaded_count_label(50, 240);
    assert!(loaded_partial.contains("50") && loaded_partial.contains("240"));
    let loaded_all = archived_session_loaded_count_label(12, 12);
    assert!(loaded_all.contains("12") && !loaded_all.contains('/'));

    let summary = archived_container_summary_label(2, 1, 5);
    assert!(summary.contains("2") && summary.contains("1") && summary.contains("5"));

    let session = AgentSession {
        id: VibexSessionId::parse("session_archive_filter_probe").unwrap(),
        title: "Refactor OAuth flow".into(),
        project_id: ProjectId::new(),
        workspace_id: vibex_core::WorkspaceId::new(),
        workspace_root: "/tmp/vibex-archive-filter-probe".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 100,
        updated_at_ms: 200,
        last_message_at_ms: 250,
        archived_at_ms: Some(300),
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };

    assert_eq!(
        archived_session_sort_key(&session, ArchivedSortOrder::Archived),
        300
    );
    assert_eq!(
        archived_session_sort_key(&session, ArchivedSortOrder::Active),
        250
    );
    assert_eq!(
        archived_session_sort_key(&session, ArchivedSortOrder::Created),
        100
    );
    assert!(archived_session_matches_query(
        &session, "Core API", "oauth"
    ));
    assert!(archived_session_matches_query(
        &session, "Core API", "core api"
    ));
    assert!(archived_session_matches_query(
        &session, "Core API", "codex"
    ));
    assert!(!archived_session_matches_query(
        &session,
        "Core API",
        "unrelated"
    ));
}

#[gpui::test]
fn onboarding_full_window_flow_renders_and_transitions_cleanly(cx: &mut gpui::TestAppContext) {
    struct LocaleResetGuard;
    impl Drop for LocaleResetGuard {
        fn drop(&mut self) {
            locale::apply_locale(LocaleMode::En);
        }
    }
    let _reset = LocaleResetGuard;

    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    // Default onboarding renders through NSH (`OnboardingRenderer::Nsh`), whose
    // background `"nsh-engine"` thread wakes the GPUI foreground queue on mount.
    cx.executor().allow_parking();
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    // Headless test instances without a config stay closed by default so
    // existing workbench tests are unaffected.
    workbench.read_with(cx, |this, _| {
        assert!(!this.onboarding.open);
        assert!(!this.is_first_run_onboarding_open());
        assert_eq!(
            this.onboarding.renderer,
            crate::onboarding_nsh::OnboardingRenderer::Gpui
        );
    });

    // Activate first-run onboarding and render all four steps in both
    // Light and Dark themes without requiring any field to be configured.
    workbench.update(cx, |this, cx| {
        this.startup_loading = false;
        this.onboarding.open = true;
        this.onboarding.reentry = false;
        this.onboarding.step = onboarding::OnboardingStep::Welcome;
        cx.notify();
    });

    for mode in [ModelThemeMode::Light, ModelThemeMode::Dark] {
        cx.update(|window, cx| {
            workbench.update(cx, |this, cx| {
                this.onboarding_set_theme(mode, window, cx);
            });
        });
        for step in onboarding::OnboardingStep::ALL {
            workbench.update(cx, |this, cx| {
                this.set_onboarding_step(step, cx);
                assert_eq!(this.onboarding.step, step);
                assert_eq!(this.ui_state.onboarding.last_step, step.index());
                assert!(this.is_first_run_onboarding_open());
            });
            if step == onboarding::OnboardingStep::Welcome {
                for surface in onboarding::WelcomeShowcaseSurface::ALL {
                    workbench.update(cx, |this, cx| {
                        this.onboarding_hover_welcome_surface(surface, true, cx);
                        assert_eq!(this.onboarding.welcome_showcase_surface, surface);
                        assert_eq!(this.onboarding.welcome_showcase_hovered, Some(surface));
                    });
                    cx.update(|window, cx| {
                        let _ = window.draw(cx);
                    });
                    workbench.update(cx, |this, cx| {
                        this.onboarding_hover_welcome_surface(surface, false, cx);
                        assert_eq!(this.onboarding.welcome_showcase_hovered, None);
                    });
                }
            } else {
                cx.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            cx.run_until_parked();
        }
    }

    // Locale and close behavior changes apply immediately during onboarding.
    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            this.onboarding_set_locale(LocaleMode::ZhCn, window, cx);
            this.onboarding_set_close_behavior(CloseBehavior::Quit, cx);
            assert_eq!(this.ui_state.appearance.locale, LocaleMode::ZhCn);
            assert_eq!(
                this.ui_state.desktop_behavior.close_behavior,
                CloseBehavior::Quit
            );
        });
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    // Skipping first-run onboarding persists Dismissed and exposes the workbench.
    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            this.dismiss_onboarding(window, cx);
            assert!(!this.onboarding.open);
            assert!(!this.is_first_run_onboarding_open());
            assert_eq!(
                this.ui_state.onboarding.outcome,
                vibex_desktop_model::OnboardingOutcome::Dismissed
            );
            assert!(this.ui_state.onboarding.completed_at_ms.is_some());
        });
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    // Re-opening from Settings -> General enters re-entry mode and closing
    // it preserves the prior outcome without overwriting last_step.
    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            let prior_step = this.ui_state.onboarding.last_step;
            this.open_onboarding_reentry(window, cx);
            assert!(this.onboarding.open);
            assert!(this.onboarding.reentry);
            assert!(!this.is_first_run_onboarding_open());
            assert_eq!(this.onboarding.step, onboarding::OnboardingStep::Welcome);
            this.set_onboarding_step(onboarding::OnboardingStep::Appearance, cx);
            assert_eq!(this.ui_state.onboarding.last_step, prior_step);
            this.dismiss_onboarding(window, cx);
            assert!(!this.onboarding.open);
            assert_eq!(
                this.ui_state.onboarding.outcome,
                vibex_desktop_model::OnboardingOutcome::Dismissed
            );
        });
    });

    // Completing onboarding persists Completed even without a workspace.
    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            this.ui_state.onboarding = vibex_desktop_model::OnboardingUiState::default();
            this.onboarding.open = true;
            this.onboarding.reentry = false;
            this.set_onboarding_step(onboarding::OnboardingStep::Workspace, cx);
            this.complete_onboarding_with_action(None, window, cx);
            assert!(!this.onboarding.open);
            assert_eq!(
                this.ui_state.onboarding.outcome,
                vibex_desktop_model::OnboardingOutcome::Completed
            );
            assert!(this.ui_state.onboarding.completed_at_ms.is_some());
        });
    });

    // Runtime reconciliation auto-skips onboarding when existing user
    // sessions are already present.
    workbench.update(cx, |this, cx| {
        this.ui_state.onboarding = vibex_desktop_model::OnboardingUiState::default();
        this.onboarding.open = true;
        this.onboarding.reentry = false;
        this.sessions.push(AgentSession {
            id: VibexSessionId::new(),
            title: "Existing session".into(),
            project_id: ProjectId::new(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/workspace/existing".into(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 250,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        });
        this.reconcile_onboarding_on_runtime_ready(cx);
        assert!(!this.onboarding.open);
        assert_eq!(
            this.ui_state.onboarding.outcome,
            vibex_desktop_model::OnboardingOutcome::AutoSkippedExistingUser
        );
    });
}

#[gpui::test]
fn nsh_onboarding_flow_handles_all_five_steps_capabilities_and_dual_renderer_reentry(
    cx: &mut gpui::TestAppContext,
) {
    use crate::onboarding_nsh::{OnboardingNshCommand, OnboardingNshStep, OnboardingRenderer};

    cx.update(gpui_component::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    // Mounting `OnboardingRenderer::Nsh` spawns the background `"nsh-engine"`
    // thread, which wakes the GPUI foreground queue from a foreign thread.
    cx.executor().allow_parking();

    let (workbench, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.onboarding.mark_completed(1_000);
        VibexWorkbench::with_initial_state(None, ui_state, None, window, cx)
    });
    cx.run_until_parked();

    assert_eq!(
        workbench.read_with(cx, |this, _| this.onboarding.renderer),
        OnboardingRenderer::Gpui
    );

    workbench.update_in(cx, |this, window, cx| {
        this.startup_loading = false;
        this.open_onboarding_reentry_with_renderer(OnboardingRenderer::Nsh, window, cx);
    });
    assert!(workbench.read_with(cx, |this, _| {
        this.onboarding.open
            && this.onboarding.reentry
            && this.onboarding.renderer == OnboardingRenderer::Nsh
            && this.onboarding.nsh_host.is_some()
    }));

    for step in OnboardingNshStep::ALL {
        workbench.update_in(cx, |this, window, cx| {
            this.handle_onboarding_nsh_command(OnboardingNshCommand::SetStep(step), window, cx);
        });
        assert_eq!(
            workbench.read_with(cx, |this, _| this.onboarding.nsh_step),
            step
        );
    }

    workbench.update_in(cx, |this, window, cx| {
        this.handle_onboarding_nsh_command(
            OnboardingNshCommand::SetComputerUseEnabled(true),
            window,
            cx,
        );
        this.handle_onboarding_nsh_command(
            OnboardingNshCommand::SetSpeechEnabled(true),
            window,
            cx,
        );
        this.handle_onboarding_nsh_command(
            OnboardingNshCommand::SetWorktreeDefault(true),
            window,
            cx,
        );
    });
    assert!(workbench.read_with(cx, |this, _| this.ui_state().computer.enabled));
    assert!(workbench.read_with(cx, |this, _| this.ui_state().speech.enabled));
    assert_eq!(
        workbench.read_with(cx, |this, _| {
            this.ui_state().workbench.default_new_session_location
        }),
        vibex_desktop_model::NewSessionLocation::NewWorktree
    );

    workbench.update_in(cx, |this, window, cx| {
        this.open_onboarding_reentry_with_renderer(OnboardingRenderer::Gpui, window, cx);
    });
    assert!(workbench.read_with(cx, |this, _| {
        this.onboarding.open
            && this.onboarding.renderer == OnboardingRenderer::Gpui
            && this.onboarding.nsh_host.is_none()
    }));

    workbench.update_in(cx, |this, window, cx| {
        this.dismiss_onboarding(window, cx);
    });
    assert!(!workbench.read_with(cx, |this, _| this.onboarding.open));
}

#[gpui::test]
fn sidebar_and_title_bar_support_project_rename_and_double_click_inline_rename(
    cx: &mut gpui::TestAppContext,
) {
    let temp_default_project = ProjectRecord {
        id: ProjectId::new(),
        name: "sessions".into(),
        root_path: "/tmp/vibex/sessions".into(),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    assert_eq!(
        project_display_name(locale::ResolvedLocale::En, &temp_default_project),
        "Temporary session"
    );
    let temp_renamed_project = ProjectRecord {
        name: "Scratchpad".into(),
        ..temp_default_project
    };
    assert_eq!(
        project_display_name(locale::ResolvedLocale::En, &temp_renamed_project),
        "Scratchpad"
    );

    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.sidebar.hierarchy_mode = SidebarHierarchyMode::Compact;
        ui_state
            .sidebar
            .organization
            .create_folder("folder_alpha", "Folder Alpha", None, None);
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let project_id = ProjectId::parse("project_alpha").expect("valid project id");
    let workspace_id =
        vibex_core::WorkspaceId::parse("workspace_alpha").expect("valid workspace id");
    let session_id = VibexSessionId::parse("session_alpha").expect("valid session id");
    let group_member_id =
        VibexSessionId::parse("session_group_member").expect("valid group member session id");

    workbench.update(cx, |this, cx| {
        this.runtime_status = RuntimeStatus::Ready;
        this.startup_loading = false;
        this.onboarding.open = false;
        this.ui_state.workbench.active_tab = "agent".into();
        let project = ProjectRecord {
            id: project_id.clone(),
            name: "Project Alpha".into(),
            root_path: "/workspace/project_alpha".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let workspace = WorkspaceRecord {
            id: workspace_id.clone(),
            project_id: project_id.clone(),
            root_path: "/workspace/project_alpha".into(),
            mode: WorkspaceMode::CurrentCheckout,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        this.workspaces = vec![(project, workspace)];
        let make_session = |id: &VibexSessionId, title: &str| AgentSession {
            id: id.clone(),
            title: title.into(),
            project_id: project_id.clone(),
            workspace_id: workspace_id.clone(),
            workspace_root: "/workspace/project_alpha".into(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 250,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        this.sessions = vec![
            make_session(&session_id, "Alpha Session"),
            make_session(&group_member_id, "Grouped Session"),
        ];
        this.selected_session_id = Some(session_id.clone());
        this.sidebar_state.collapsed_ids.remove("project_alpha");
        assert!(this.ui_state.sidebar.organization.create_group(
            "group_alpha",
            "Group Alpha",
            "project_alpha",
            "workspace_alpha",
            &[group_member_id.as_str().to_string()],
            &BTreeMap::from([(
                group_member_id.as_str().to_string(),
                "workspace_alpha".to_string(),
            )]),
            None,
        ));
        this.invalidate_sidebar_projection_cache();
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let simulate_double_click = |cx: &mut gpui::VisualTestContext,
                                 position: gpui::Point<Pixels>| {
        for click_count in [1usize, 2usize] {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: gpui::Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: gpui::Modifiers::none(),
                click_count,
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
    };

    // 1. Folder row: double-click enters inline rename and preserves expansion state.
    let folder_bounds = cx
        .debug_bounds("sidebar-folder-row-folder_alpha")
        .expect("folder row should be laid out");
    let folder_collapsed_before = workbench.read_with(cx, |this, _| {
        this.ui_state
            .sidebar
            .organization
            .collapsed_folder_ids
            .contains("folder_alpha")
    });
    simulate_double_click(cx, folder_bounds.center());
    workbench.read_with(cx, |this, cx| {
        assert_eq!(
            this.sidebar_rename_target,
            Some(SidebarRenameTarget::Folder("folder_alpha".to_string()))
        );
        assert_eq!(
            this.sidebar_rename_input.read(cx).value().as_str(),
            "Folder Alpha"
        );
        assert_eq!(
            this.ui_state
                .sidebar
                .organization
                .collapsed_folder_ids
                .contains("folder_alpha"),
            folder_collapsed_before
        );
    });
    workbench.update(cx, |this, cx| this.cancel_sidebar_rename(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    // 2. Project row: double-click enters inline rename and preserves expansion state.
    let project_bounds = cx
        .debug_bounds("sidebar-project-row-project_alpha")
        .expect("project row should be laid out");
    let project_collapsed_before = workbench.read_with(cx, |this, _| {
        this.sidebar_state.collapsed_ids.contains("project_alpha")
    });
    simulate_double_click(cx, project_bounds.center());
    workbench.read_with(cx, |this, cx| {
        assert_eq!(
            this.sidebar_rename_target,
            Some(SidebarRenameTarget::Project(project_id.clone()))
        );
        assert_eq!(
            this.sidebar_rename_input.read(cx).value().as_str(),
            "Project Alpha"
        );
        assert_eq!(
            this.sidebar_state.collapsed_ids.contains("project_alpha"),
            project_collapsed_before
        );
    });
    workbench.update(cx, |this, cx| this.cancel_sidebar_rename(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    // 3. Session group row: double-click enters inline rename and preserves expansion state.
    let group_bounds = cx
        .debug_bounds("sidebar-group-row-group_alpha")
        .expect("group row should be laid out");
    let group_collapsed_before = workbench.read_with(cx, |this, _| {
        this.ui_state
            .sidebar
            .organization
            .group_is_collapsed("group_alpha")
    });
    simulate_double_click(cx, group_bounds.center());
    workbench.read_with(cx, |this, cx| {
        assert_eq!(
            this.sidebar_rename_target,
            Some(SidebarRenameTarget::Group("group_alpha".to_string()))
        );
        assert_eq!(
            this.sidebar_rename_input.read(cx).value().as_str(),
            "Group Alpha"
        );
        assert_eq!(
            this.ui_state
                .sidebar
                .organization
                .group_is_collapsed("group_alpha"),
            group_collapsed_before
        );
    });
    workbench.update(cx, |this, cx| this.cancel_sidebar_rename(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    // 4. Session row: double-click enters inline session rename.
    let session_bounds = cx
        .debug_bounds("sidebar-session-select-session_alpha")
        .expect("session row should be laid out");
    simulate_double_click(cx, session_bounds.center());
    workbench.read_with(cx, |this, cx| {
        assert_eq!(
            this.sidebar_rename_target,
            Some(SidebarRenameTarget::Session(session_id.clone()))
        );
        assert_eq!(
            this.sidebar_rename_input.read(cx).value().as_str(),
            "Alpha Session"
        );
    });
    workbench.update(cx, |this, cx| this.cancel_sidebar_rename(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    // 5. Title bar session title: double-click enters inline title-bar rename.
    let title_bounds = cx
        .debug_bounds("title-session-title")
        .expect("title bar session title should be laid out");
    simulate_double_click(cx, title_bounds.center());
    workbench.read_with(cx, |this, cx| {
        assert_eq!(
            this.sidebar_rename_target,
            Some(SidebarRenameTarget::TitleSession(session_id.clone()))
        );
        assert_eq!(
            this.sidebar_rename_input.read(cx).value().as_str(),
            "Alpha Session"
        );
    });
    assert!(
        cx.debug_bounds("title-session-rename").is_some(),
        "inline rename input should mount inside the title bar heading"
    );
    workbench.update(cx, |this, cx| this.cancel_sidebar_rename(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("title-session-title").is_some(),
        "canceling title rename should restore the title bar session title"
    );
}

#[test]
fn remote_sidebar_sync_fetches_and_applies_before_reconcile() {
    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("load_agent_overview should remain inspectable");
    assert!(
        overview.contains("backend.sidebar().sidebar_organization().await.ok()"),
        "remote overviews must fetch the authoritative sidebar organization"
    );
    let apply_idx = overview
        .find("this.apply_remote_sidebar_organization_snapshot(snapshot);")
        .expect("load_agent_overview must apply remote sidebar organization");
    let reconcile_idx = overview
        .find("this.reconcile_sidebar_state();")
        .expect("load_agent_overview must reconcile sidebar state");
    assert!(
        apply_idx < reconcile_idx,
        "remote sidebar organization must apply before reconcile_sidebar_state"
    );

    let reset = source
        .split_once("    fn reset_authority_state(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("reset_authority_state should remain inspectable");
    assert!(
        !reset.contains("sidebar_store.disconnect_runtime")
            && !reset.contains("clear_pending_mutations"),
        "switching focal authority must not discard queued sidebar mutations for other online runtimes"
    );
    assert!(reset.contains("self.invalidate_sidebar_projection_cache();"));
}

#[gpui::test]
fn sidebar_store_preserves_remote_mutations_across_authority_switches_and_isolates_projections(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        assert!(ui_state.sidebar.organization.create_folder(
            "local-folder",
            "Local Old",
            Some("project_local".to_string()),
            None,
        ));
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        // Seed a remote-b arrangement and mirror, plus a warm projection cache for remote-a.
        let project_b = ProjectId::parse("project_remote_b").unwrap();
        let ws_b = vibex_core::WorkspaceId::parse("workspace_remote_b").unwrap();
        this.ui_state
            .sidebar
            .mutate_arrangement_for("server:remote-b", |arrangement| {
                assert!(arrangement.organization.create_folder(
                    "folder-b",
                    "Before B",
                    Some(project_b.as_str().to_string()),
                    None,
                ));
            });
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-b".to_string(),
            display_name: "Remote B".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: project_b.clone(),
                name: "Project B".to_string(),
                root_path: "/srv/project-b".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: ws_b,
                project_id: project_b,
                root_path: "/srv/project-b".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: Vec::new(),
            session_groups: Vec::new(),
            organization: Some(
                this.sidebar_organization_view_for("server:remote-b")
                    .to_remote(),
            ),
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });
        let cached_a = Rc::new(Vec::new());
        this.sidebar_store
            .store_projection("remote-a", cached_a.clone());
        let rev_a_before = this.sidebar_store.projection_revision("remote-a");

        // Queue 3 mutations on remote-b directly without switching focal authority.
        for (idx, name) in ["Step 1", "Step 2", "Step 3"].into_iter().enumerate() {
            this.sidebar_store.enqueue_mutation(
                "remote-b",
                PendingRemoteSidebarMutation {
                    mutation: vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
                        folder_id: "folder-b".to_string(),
                        name: name.to_string(),
                    },
                    authority_key: "server:remote-b".to_string(),
                    local_created_folder_id: None,
                    local_created_group_id: None,
                    local_enqueued_message_id: None,
                },
            );
            assert_eq!(
                this.sidebar_store.mutation_epoch("remote-b"),
                idx as u64 + 1
            );
        }
        assert!(this.sidebar_store.has_in_flight_mutations("remote-b"));

        // Switch focal authority away (reset_authority_state + activate_sidebar_authority).
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-a", cx);

        // Remote B's 3 queued mutations and sync generation must survive untouched.
        assert_eq!(
            this.sidebar_store
                .get("remote-b")
                .map(|entry| entry.pending_mutations.len()),
            Some(3),
            "focal authority switch must not drop another runtime's pending sidebar mutations"
        );
        assert_eq!(this.sidebar_store.sync_generation("remote-b"), 0);

        // A stale mirror poll for remote-b while mutations are in flight must not clobber
        // remote-b's optimistic organization.
        let mut stale_mirror = this.sidebar_mirrors.get("remote-b").unwrap().clone();
        stale_mirror.organization = Some(vibex_core::RemoteSidebarOrganizationSnapshot {
            revision: 0,
            folders: vec![vibex_core::RemoteSidebarFolder {
                id: "folder-b".to_string(),
                name: "Stale Server Name".to_string(),
                project_id: Some("project_remote_b".to_string()),
                workspace_id: None,
                auto_archive_after_days: None,
            }],
            ..Default::default()
        });
        let preserve_org = this.sidebar_store.has_in_flight_mutations("remote-b");
        assert!(preserve_org);
        this.sidebar_mirrors
            .upsert_with_barrier(stale_mirror, preserve_org);
        assert_eq!(
            this.sidebar_mirrors
                .get("remote-b")
                .and_then(|m| m.organization.as_ref())
                .and_then(|org| org.folders.first())
                .map(|f| f.name.as_str()),
            Some("Before B"),
            "anti-rebound barrier must protect optimistic organization while queue is non-empty"
        );

        // Editing parked LOCAL_RUNTIME_ID via the unified runtime mutation entrypoint works
        // while focal authority stays on remote-a, and never invalidates remote-a's cache.
        this.enqueue_sidebar_mutation_for_runtime(
            LOCAL_RUNTIME_ID,
            vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
                folder_id: "local-folder".to_string(),
                name: "Local Renamed While Parked".to_string(),
            },
            cx,
        )
        .expect("parked local mutation via unified entrypoint should succeed");
        assert_eq!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .organization
                .folder("local-folder")
                .map(|f| f.name.as_str()),
            Some("Local Renamed While Parked")
        );
        assert_eq!(this.ui_state.sidebar.active_authority(), "server:remote-a");
        assert_eq!(
            this.sidebar_store.projection_revision("remote-a"),
            rev_a_before,
            "invalidating local projection must not bump remote-a's projection revision"
        );
        assert!(
            this.sidebar_store
                .cached_projection("remote-a")
                .is_some_and(|rc| Rc::ptr_eq(&rc, &cached_a)),
            "remote-a's cached projection must stay warm when local or remote-b changes"
        );

        // Explicitly disconnecting remote-b clears only remote-b's queue and bumps its generation.
        this.sidebar_store.disconnect_runtime("remote-b");
        assert!(!this.sidebar_store.has_in_flight_mutations("remote-b"));
        assert_eq!(this.sidebar_store.sync_generation("remote-b"), 1);
        assert_eq!(this.sidebar_store.sync_generation("remote-a"), 0);
    });
}

#[gpui::test]
fn phase3_direct_non_focal_edits_isolate_focal_state_and_offline_collapse(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        assert!(ui_state.sidebar.organization.create_folder(
            "folder_shared",
            "Local Folder",
            Some("project_shared".to_string()),
            None,
        ));
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let shared_project = ProjectId::parse("project_shared").unwrap();
        let primary_ws = vibex_core::WorkspaceId::parse("workspace_primary").unwrap();
        let worktree_ws = vibex_core::WorkspaceId::parse("workspace_worktree").unwrap();
        let shared_session = VibexSessionId::parse("session_shared").unwrap();
        let wt_session = VibexSessionId::parse("session_worktree").unwrap();
        let local_selected = VibexSessionId::parse("session_focal_selected").unwrap();
        this.selected_session_id = Some(local_selected.clone());

        // Seed offline remote-b with the SAME project/folder/session IDs plus a worktree.
        this.ui_state
            .sidebar
            .mutate_arrangement_for("server:remote-b", |arrangement| {
                assert!(arrangement.organization.create_folder(
                    "folder_shared",
                    "Remote B Folder",
                    Some(shared_project.as_str().to_string()),
                    None,
                ));
            });
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-b".to_string(),
            display_name: "Remote B".to_string(),
            is_live: false,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: shared_project.clone(),
                name: "Shared Project".to_string(),
                root_path: "/srv/shared".to_string(),
            }],
            workspaces: vec![
                crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: primary_ws.clone(),
                    project_id: shared_project.clone(),
                    root_path: "/srv/shared".to_string(),
                    branch: Some("main".to_string()),
                    is_worktree: false,
                },
                crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: worktree_ws.clone(),
                    project_id: shared_project.clone(),
                    root_path: "/srv/shared/.worktrees/feat".to_string(),
                    branch: Some("feat/phase3".to_string()),
                    is_worktree: true,
                },
            ],
            sessions: vec![
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: shared_session.clone(),
                    workspace_id: primary_ws.clone(),
                    project_id: shared_project.clone(),
                    title: "Remote Shared Session".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 100,
                    updated_at_ms: 200,
                    last_message_at_ms: Some(200),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: wt_session.clone(),
                    workspace_id: worktree_ws.clone(),
                    project_id: shared_project.clone(),
                    title: "Remote Worktree Session".to_string(),
                    agent_id: "claude".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 150,
                    updated_at_ms: 250,
                    last_message_at_ms: Some(250),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
            ],
            session_groups: Vec::new(),
            organization: Some(
                this.sidebar_organization_view_for("server:remote-b")
                    .to_remote(),
            ),
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // 1. Same-ID cross-runtime UI state isolation (rename, context menu, appearance popover).
        this.sidebar_rename_runtime_id = Some("remote-b".to_string());
        assert!(this.sidebar_rename_runtime_matches("remote-b"));
        assert!(!this.sidebar_rename_runtime_matches(LOCAL_RUNTIME_ID));

        this.sidebar_context_menu_runtime_id = Some("remote-b".to_string());
        assert!(this.sidebar_context_menu_runtime_matches("remote-b"));
        assert!(!this.sidebar_context_menu_runtime_matches(LOCAL_RUNTIME_ID));

        this.set_sidebar_project_appearance_popover_for_runtime(
            Some("remote-b".to_string()),
            Some(shared_project.as_str().to_string()),
            cx,
        );
        assert!(this.sidebar_project_appearance_popover_matches("remote-b", "project_shared"));
        assert!(!this.sidebar_project_appearance_popover_matches(
            LOCAL_RUNTIME_ID,
            "project_shared"
        ));

        // 2. Unified offline projection preserves Detailed worktree hierarchy and caches per runtime.
        let offline_rt = this.sidebar_runtime_render_context("remote-b", false, false);
        assert!(!offline_rt.editable);
        assert!(!offline_rt.is_focal);
        let offline_groups = this.sidebar_workspace_groups_for_runtime("remote-b", "");
        assert_eq!(offline_groups.len(), 1);
        assert_eq!(
            offline_groups[0].workspaces.len(),
            2,
            "unified offline projection must preserve both primary and worktree workspaces"
        );
        assert!(
            offline_groups[0]
                .workspaces
                .iter()
                .any(|ws| ws.workspace.id == worktree_ws && ws.sessions.len() == 1)
        );
        assert!(this.sidebar_store.cached_projection("remote-b").is_some());

        // 3. Offline remote runtime rejects write mutations, while local collapse/expand still works.
        let write_err = this.enqueue_sidebar_mutation_for_runtime(
            "remote-b",
            vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
                folder_id: "folder_shared".to_string(),
                name: "Should Not Apply Offline".to_string(),
            },
            cx,
        );
        assert!(
            write_err.is_err(),
            "offline remote runtime with no backend must reject write mutations"
        );
        assert_eq!(
            this.ui_state
                .sidebar
                .arrangement_for("server:remote-b")
                .organization
                .folder("folder_shared")
                .map(|f| f.name.as_str()),
            Some("Remote B Folder")
        );
        assert!(!this.sidebar_store.has_in_flight_mutations("remote-b"));

        this.toggle_sidebar_project_for_runtime("remote-b", "project_shared", cx);
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for("server:remote-b")
                .collapsed_project_ids
                .contains("project_shared"),
            "offline runtime must still permit local collapse/expand"
        );
        assert!(
            !this
                .ui_state
                .sidebar
                .collapsed_project_ids
                .contains("project_shared"),
            "toggling offline remote-b project must not collapse focal local project with the same ID"
        );
        assert_eq!(this.selected_session_id, Some(local_selected.clone()));

        // 4. Cross-runtime drag target mismatch is rejected.
        let moving = vec![SidebarOrganizationItem::Session(
            shared_session.as_str().to_string(),
        )];
        this.set_sidebar_organization_drop_target_for_runtime(
            "remote-b".to_string(),
            moving.clone(),
            SidebarOrganizationItem::Folder("folder_shared".to_string()),
            SidebarOrganizationDropPosition::Into,
            cx,
        );
        assert!(this.sidebar_organization_drop_target.is_some());
        assert!(
            !this.apply_sidebar_organization_drop_for_runtime(LOCAL_RUNTIME_ID, &moving, cx),
            "drop target set on remote-b must not apply to focal local runtime"
        );

        // 5. Direct non-focal online edits (parked LOCAL_RUNTIME_ID while focal is server:remote-a)
        //    mutate LOCAL_RUNTIME_ID's arrangement and mirror without disturbing focal state.
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            display_name: "Local".to_string(),
            is_live: true,
            synced_at_ms: Some(2_000),
            projects: vec![SidebarProjectMirror {
                id: shared_project.clone(),
                name: "Local Shared Project".to_string(),
                root_path: "/local/shared".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: primary_ws.clone(),
                project_id: shared_project.clone(),
                root_path: "/local/shared".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![crate::sidebar_mirror::SidebarSessionMirror {
                id: shared_session.clone(),
                workspace_id: primary_ws.clone(),
                project_id: shared_project.clone(),
                title: "Local Shared Session".to_string(),
                agent_id: "codex".to_string(),
                state: "idle".to_string(),
                created_at_ms: 100,
                updated_at_ms: 200,
                last_message_at_ms: Some(200),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention: false,
                is_running: false,
            }],
            session_groups: Vec::new(),
            organization: Some(this.sidebar_organization_view().to_remote()),
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });
        this.activate_sidebar_authority("server:remote-a", cx);
        assert_eq!(this.ui_state.sidebar.active_authority(), "server:remote-a");

        let (created_folder_id, _) = this
            .enqueue_sidebar_mutation_for_runtime_with_ids(
                LOCAL_RUNTIME_ID,
                vibex_core::RemoteSidebarOrganizationMutation::CreateFolder {
                    name: "Direct Non-Focal Folder".to_string(),
                    project_id: Some("project_shared".to_string()),
                    workspace_id: None,
                    parent_folder_id: None,
                },
                cx,
            )
            .expect("creating folder on non-focal online local runtime should succeed");
        this.enqueue_sidebar_mutation_for_runtime(
            LOCAL_RUNTIME_ID,
            vibex_core::RemoteSidebarOrganizationMutation::SetSessionPinned {
                session_id: shared_session.as_str().to_string(),
                pinned: true,
            },
            cx,
        )
        .expect("pinning session on non-focal online local runtime should succeed");
        this.set_sidebar_organization_drop_target_for_runtime(
            LOCAL_RUNTIME_ID.to_string(),
            moving.clone(),
            SidebarOrganizationItem::Folder(created_folder_id.clone()),
            SidebarOrganizationDropPosition::Into,
            cx,
        );
        assert!(this.apply_sidebar_organization_drop_for_runtime(
            LOCAL_RUNTIME_ID,
            &moving,
            cx
        ));

        // Verify parked LOCAL_RUNTIME_ID updated both arrangement and mirror...
        let local_arrangement = this
            .ui_state
            .sidebar
            .arrangement_for(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(
            local_arrangement
                .organization
                .folder(&created_folder_id)
                .map(|f| f.name.as_str()),
            Some("Direct Non-Focal Folder")
        );
        assert!(
            local_arrangement
                .pinned_session_ids
                .contains(shared_session.as_str())
        );
        assert_eq!(
            local_arrangement
                .organization
                .parent_of(&SidebarOrganizationItem::Session(
                    shared_session.as_str().to_string()
                )),
            Some(created_folder_id.clone())
        );
        assert!(
            this.sidebar_mirrors
                .get(LOCAL_RUNTIME_ID)
                .and_then(|m| m.organization.as_ref())
                .is_some_and(|org| org.pinned_session_ids.contains(&shared_session.as_str().to_string()))
        );

        // ...while focal server:remote-a workbench stayed completely untouched.
        assert_eq!(this.ui_state.sidebar.active_authority(), "server:remote-a");
        assert_eq!(this.selected_session_id, Some(local_selected));
        assert!(
            this.ui_state
                .sidebar
                .organization
                .folder(&created_folder_id)
                .is_none()
        );
        assert!(
            !this
                .ui_state
                .sidebar
                .pinned_session_ids
                .contains(shared_session.as_str())
        );
    });
}

fn phase4_test_registered_runtime(id: &str, name: &str) -> RegisteredRuntime {
    let credential = crate::remote_client::DesktopRemoteCredential {
        schema_version: "1".to_string(),
        record: vibex_remote_client::RemoteCredentialRecord {
            server_url: "http://127.0.0.1:18765".to_string(),
            auth: vibex_core::RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "token".to_string(),
            },
            device_identity_public_key: "pub".to_string(),
            server_identity_public_key: Some("srv".to_string()),
        },
        identity_private_key: "priv".to_string(),
        expected_server_id: id.to_string(),
        allow_insecure_local_dev: true,
        display_name: Some(name.to_string()),
        server_kind: vibex_core::RemoteServerKind::Headless,
        pinned_tls_certificate_der: None,
        relay: None,
    };
    RegisteredRuntime {
        id: id.to_string(),
        display_name: Some(name.to_string()),
        credential,
        added_at_ms: 100,
        last_connected_at_ms: None,
        auto_connect: false,
        trust_tier: vibex_core::PeerTrustTier::SameOwner,
        default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
    }
}

#[gpui::test]
fn phase4_tabs_and_grouped_toolbar_routing_respect_target_runtime_and_offline_bounds(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(gpui_tokio::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        // Register remote-a (focal) and remote-c (offline) alongside parked online local.
        this.runtime_registry
            .runtimes
            .push(phase4_test_registered_runtime("remote-a", "Remote A"));
        this.runtime_registry
            .runtimes
            .push(phase4_test_registered_runtime("remote-c", "Remote C"));
        this.runtime_registry.active_runtime_id = "remote-a".to_string();
        this.activate_sidebar_authority("server:remote-a", cx);

        let focal_proj = ProjectId::parse("project_focal_a").unwrap();
        let focal_ws = vibex_core::WorkspaceId::parse("workspace_focal_a").unwrap();
        let focal_sess = VibexSessionId::parse("session_focal_a").unwrap();
        this.workspaces = vec![(
            ProjectRecord {
                id: focal_proj.clone(),
                name: "Focal A".to_string(),
                root_path: "/srv/focal-a".to_string(),
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            WorkspaceRecord {
                id: focal_ws.clone(),
                project_id: focal_proj.clone(),
                root_path: "/srv/focal-a".to_string(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
        )];
        this.sessions_loaded = true;
        this.selected_session_id = Some(focal_sess.clone());

        let local_proj = ProjectId::parse("project_local_b").unwrap();
        let local_ws = vibex_core::WorkspaceId::parse("workspace_local_b").unwrap();
        let local_sess = VibexSessionId::parse("session_local_b").unwrap();
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            display_name: "Local".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: local_proj.clone(),
                name: "Local Project".to_string(),
                root_path: "/local/b".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: local_ws.clone(),
                project_id: local_proj.clone(),
                root_path: "/local/b".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![crate::sidebar_mirror::SidebarSessionMirror {
                id: local_sess,
                workspace_id: local_ws,
                project_id: local_proj.clone(),
                title: "Local Session".to_string(),
                agent_id: "codex".to_string(),
                state: "idle".to_string(),
                created_at_ms: 100,
                updated_at_ms: 200,
                last_message_at_ms: Some(200),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention: false,
                is_running: false,
            }],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        let offline_proj = ProjectId::parse("project_offline_c").unwrap();
        let offline_ws = vibex_core::WorkspaceId::parse("workspace_offline_c").unwrap();
        let offline_sess = VibexSessionId::parse("session_offline_c").unwrap();
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-c".to_string(),
            display_name: "Remote C".to_string(),
            is_live: false,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: offline_proj.clone(),
                name: "Offline Project".to_string(),
                root_path: "/srv/offline-c".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: offline_ws.clone(),
                project_id: offline_proj.clone(),
                root_path: "/srv/offline-c".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![crate::sidebar_mirror::SidebarSessionMirror {
                id: offline_sess,
                workspace_id: offline_ws,
                project_id: offline_proj.clone(),
                title: "Offline Session".to_string(),
                agent_id: "claude".to_string(),
                state: "idle".to_string(),
                created_at_ms: 100,
                updated_at_ms: 200,
                last_message_at_ms: Some(200),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention: false,
                is_running: false,
            }],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // 1. Tabs mode targeting non-focal online Tab (LOCAL_RUNTIME_ID).
        this.ui_state.sidebar.runtime_scope = vibex_desktop_model::SidebarRuntimeScope::All;
        this.ui_state.sidebar.multi_instance_layout =
            vibex_desktop_model::SidebarMultiInstanceLayout::Tabs;
        this.select_sidebar_instance_tab(LOCAL_RUNTIME_ID, false, cx);
        assert_eq!(
            this.sidebar_toolbar_target_runtime_id().as_deref(),
            Some(LOCAL_RUNTIME_ID)
        );
        assert!(this.sidebar_runtime_is_editable(LOCAL_RUNTIME_ID));
        assert!(this.sidebar_toolbar_has_collapsible_projects());
        assert!(!this.sidebar_toolbar_collapse_is_restore());

        // Top "Collapse All" collapses ONLY the selected tab (LOCAL_RUNTIME_ID),
        // leaving focal remote-a completely untouched.
        this.toggle_collapse_all_projects_for_toolbar(cx);
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .collapsed_project_ids
                .contains(local_proj.as_str())
        );
        assert!(
            !this
                .ui_state
                .sidebar
                .collapsed_project_ids
                .contains(focal_proj.as_str()),
            "Tabs-mode Collapse All must not touch focal runtime when another tab is selected"
        );
        assert!(this.sidebar_toolbar_collapse_is_restore());
        assert_eq!(this.selected_session_id, Some(focal_sess.clone()));

        // Clicking Collapse All again restores LOCAL_RUNTIME_ID.
        this.toggle_collapse_all_projects_for_toolbar(cx);
        assert!(
            !this
                .ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .collapsed_project_ids
                .contains(local_proj.as_str())
        );
        assert!(!this.sidebar_toolbar_collapse_is_restore());

        // 2. Tabs mode targeting offline Tab ("remote-c"): writes disabled, local collapse allowed.
        this.select_sidebar_instance_tab("remote-c", false, cx);
        assert_eq!(
            this.sidebar_toolbar_target_runtime_id().as_deref(),
            Some("remote-c")
        );
        assert!(
            !this.sidebar_runtime_is_editable("remote-c"),
            "offline tab must not allow write actions"
        );
        this.toggle_collapse_all_projects_for_toolbar(cx);
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for("server:remote-c")
                .collapsed_project_ids
                .contains(offline_proj.as_str()),
            "offline tab must still allow local Collapse All"
        );
        this.toggle_collapse_all_projects_for_toolbar(cx);
        assert!(
            !this
                .ui_state
                .sidebar
                .arrangement_for("server:remote-c")
                .collapsed_project_ids
                .contains(offline_proj.as_str())
        );

        // 3. Grouped mode: top toolbar has no single target runtime; top Collapse All
        //    collapses and restores projects across all visible runtimes.
        this.ui_state.sidebar.multi_instance_layout =
            vibex_desktop_model::SidebarMultiInstanceLayout::Grouped;
        assert_eq!(this.sidebar_toolbar_target_runtime_id(), None);
        this.toggle_collapse_all_projects_for_toolbar(cx);
        assert!(
            this.ui_state
                .sidebar
                .collapsed_project_ids
                .contains(focal_proj.as_str())
        );
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .collapsed_project_ids
                .contains(local_proj.as_str())
        );
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for("server:remote-c")
                .collapsed_project_ids
                .contains(offline_proj.as_str())
        );
        assert!(this.sidebar_toolbar_collapse_is_restore());

        // Restores all visible runtimes together.
        this.toggle_collapse_all_projects_for_toolbar(cx);
        assert!(this.ui_state.sidebar.collapsed_project_ids.is_empty());
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .collapsed_project_ids
                .is_empty()
        );
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for("server:remote-c")
                .collapsed_project_ids
                .is_empty()
        );

        // Instance-level Collapse All on remote-c isolates remote-c from other sections.
        this.toggle_collapse_all_projects_for_runtime("remote-c", cx);
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for("server:remote-c")
                .collapsed_project_ids
                .contains(offline_proj.as_str())
        );
        assert!(this.ui_state.sidebar.collapsed_project_ids.is_empty());
        assert!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .collapsed_project_ids
                .is_empty()
        );
        assert_eq!(this.selected_session_id, Some(focal_sess));
    });

    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            // Non-focal New Project routes to the requested runtime and marks the project picker
            // menu to open once the runtime switch arrives.
            this.open_new_project_on_runtime("remote-c".to_string(), window, cx);
            assert_eq!(
                this.pending_scoped_new_session_runtime.as_deref(),
                Some("remote-c")
            );
            assert!(this.pending_scoped_new_project_menu);

            // Reset pending switch state and confirm New Session does NOT set project-menu flag.
            this.runtime_switch_pending = None;
            this.open_new_session_on_runtime("remote-c".to_string(), window, cx);
            assert_eq!(
                this.pending_scoped_new_session_runtime.as_deref(),
                Some("remote-c")
            );
            assert!(!this.pending_scoped_new_project_menu);
            this.boot_task = None;
            this.runtime_switch_pending = None;
        });
    });

    // Verify top-toolbar New Project is hidden in Grouped mode and routed via
    // `open_new_project_on_runtime` in Tabs mode and each Grouped instance menu.
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("render_agent_sidebar should remain inspectable");
    assert!(sidebar.contains(".when(!is_grouped_mode, |this| {"));
    assert!(sidebar.contains("this.open_new_project_on_runtime("));

    let instance_menu = source
        .split_once("    fn build_aggregated_runtime_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_aggregated_instance_tabs("))
        .map(|(body, _)| body)
        .expect("build_aggregated_runtime_menu should remain inspectable");
    assert!(instance_menu.contains("this.open_new_project_on_runtime("));
}

#[gpui::test]
fn phase4_batch_mode_scopes_selection_group_clone_filter_and_tab_switches_by_runtime(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        this.runtime_registry
            .runtimes
            .push(phase4_test_registered_runtime("remote-a", "Remote A"));
        this.runtime_registry
            .runtimes
            .push(phase4_test_registered_runtime("remote-c", "Remote C"));
        this.runtime_registry.active_runtime_id = "remote-a".to_string();
        this.activate_sidebar_authority("server:remote-a", cx);
        this.sessions_loaded = true;
        let focal_sess = VibexSessionId::parse("session_focal_a").unwrap();
        this.selected_session_id = Some(focal_sess.clone());

        let p1 = ProjectId::parse("project_b1").unwrap();
        let p2 = ProjectId::parse("project_b2").unwrap();
        let ws1 = vibex_core::WorkspaceId::parse("workspace_b1").unwrap();
        let ws2 = vibex_core::WorkspaceId::parse("workspace_b2").unwrap();
        let s1 = VibexSessionId::parse("session_b1").unwrap();
        let s2 = VibexSessionId::parse("session_b2").unwrap();
        let s3 = VibexSessionId::parse("session_b3").unwrap();

        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            display_name: "Local".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![
                SidebarProjectMirror {
                    id: p1.clone(),
                    name: "Project B1".to_string(),
                    root_path: "/local/b1".to_string(),
                },
                SidebarProjectMirror {
                    id: p2.clone(),
                    name: "Project B2".to_string(),
                    root_path: "/local/b2".to_string(),
                },
            ],
            workspaces: vec![
                crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: ws1.clone(),
                    project_id: p1.clone(),
                    root_path: "/local/b1".to_string(),
                    branch: Some("main".to_string()),
                    is_worktree: false,
                },
                crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: ws2.clone(),
                    project_id: p2.clone(),
                    root_path: "/local/b2".to_string(),
                    branch: Some("main".to_string()),
                    is_worktree: false,
                },
            ],
            sessions: vec![
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: s1.clone(),
                    workspace_id: ws1.clone(),
                    project_id: p1.clone(),
                    title: "Idle 1".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 100,
                    updated_at_ms: 200,
                    last_message_at_ms: Some(200),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: s2.clone(),
                    workspace_id: ws1.clone(),
                    project_id: p1.clone(),
                    title: "Running 2".to_string(),
                    agent_id: "claude".to_string(),
                    state: "running".to_string(),
                    created_at_ms: 110,
                    updated_at_ms: 210,
                    last_message_at_ms: Some(210),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: true,
                },
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: s3.clone(),
                    workspace_id: ws2.clone(),
                    project_id: p2.clone(),
                    title: "Idle 3".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 120,
                    updated_at_ms: 220,
                    last_message_at_ms: Some(220),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
            ],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 1,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // Offline remote-c mirror
        let pc = ProjectId::parse("project_c1").unwrap();
        let wsc = vibex_core::WorkspaceId::parse("workspace_c1").unwrap();
        let sc1 = VibexSessionId::parse("session_c1").unwrap();
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-c".to_string(),
            display_name: "Remote C".to_string(),
            is_live: false,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: pc.clone(),
                name: "Offline C".to_string(),
                root_path: "/srv/c1".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: wsc.clone(),
                project_id: pc.clone(),
                root_path: "/srv/c1".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![crate::sidebar_mirror::SidebarSessionMirror {
                id: sc1,
                workspace_id: wsc,
                project_id: pc,
                title: "Offline Session".to_string(),
                agent_id: "codex".to_string(),
                state: "idle".to_string(),
                created_at_ms: 100,
                updated_at_ms: 200,
                last_message_at_ms: Some(200),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention: false,
                is_running: false,
            }],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // Enter Tabs mode on non-focal online LOCAL_RUNTIME_ID and start batch mode.
        this.ui_state.sidebar.runtime_scope = vibex_desktop_model::SidebarRuntimeScope::All;
        this.ui_state.sidebar.multi_instance_layout =
            vibex_desktop_model::SidebarMultiInstanceLayout::Tabs;
        this.select_sidebar_instance_tab(LOCAL_RUNTIME_ID, false, cx);
        this.toggle_sidebar_batch_mode(cx);

        assert!(this.sidebar_batch_mode);
        assert_eq!(
            this.sidebar_batch_runtime_id.as_deref(),
            Some(LOCAL_RUNTIME_ID)
        );
        assert!(this.sidebar_row_shows_batch_checkbox(LOCAL_RUNTIME_ID, true));
        assert!(!this.sidebar_row_shows_batch_checkbox("remote-a", true));
        assert!(!this.sidebar_row_shows_batch_checkbox("remote-c", false));

        // Select two sessions from the same project/worktree on non-focal LOCAL_RUNTIME_ID.
        this.toggle_single_batch_session_for_runtime(LOCAL_RUNTIME_ID, s1.as_str().to_string(), cx);
        this.toggle_batch_sessions_for_runtime(
            LOCAL_RUNTIME_ID,
            vec![s1.as_str().to_string(), s2.as_str().to_string()],
            cx,
        );
        assert_eq!(this.sidebar_state.selected_ids.len(), 2);

        // Group creation candidates and single-project clone guard both resolve against LOCAL_RUNTIME_ID.
        let candidates = this
            .sidebar_group_creation_candidates()
            .expect("two sessions in the same non-focal worktree should form a group");
        assert_eq!(candidates.0, p1.as_str());
        assert_eq!(candidates.1, ws1.as_str());
        assert_eq!(candidates.2.len(), 2);
        assert!(this.batch_selection_is_single_project_for_runtime(
            LOCAL_RUNTIME_ID,
            &[s1.as_str().to_string(), s2.as_str().to_string()],
        ));
        assert!(!this.batch_selection_is_single_project_for_runtime(
            LOCAL_RUNTIME_ID,
            &[s1.as_str().to_string(), s3.as_str().to_string()],
        ));

        // Select All targets LOCAL_RUNTIME_ID's 3 sessions without changing focal workbench.
        this.toggle_all_batch_sessions(cx);
        assert_eq!(this.sidebar_state.selected_ids.len(), 3);
        assert!(this.sidebar_state.selected_ids.contains(s1.as_str()));
        assert!(this.sidebar_state.selected_ids.contains(s2.as_str()));
        assert!(this.sidebar_state.selected_ids.contains(s3.as_str()));
        assert_eq!(this.selected_session_id, Some(focal_sess));

        // Session filter prunes batch selection against LOCAL_RUNTIME_ID's visible sessions (only running s2).
        let mut running_filter = SidebarSessionFilters::default();
        running_filter.toggle(SidebarSessionFilter::Running, true);
        this.set_sidebar_session_filter(running_filter, cx);
        assert_eq!(
            this.sidebar_state.selected_ids,
            BTreeSet::from([s2.as_str().to_string()])
        );
        this.set_sidebar_session_filter(SidebarSessionFilters::default(), cx);

        // Switching to offline Tab "remote-c" exits batch mode and clears selection.
        this.select_sidebar_instance_tab("remote-c", false, cx);
        assert!(!this.sidebar_batch_mode);
        assert!(this.sidebar_batch_runtime_id.is_none());
        assert!(this.sidebar_state.selected_ids.is_empty());

        // Offline runtime refuses entering batch mode directly.
        this.toggle_sidebar_batch_mode_for_runtime("remote-c", cx);
        assert!(!this.sidebar_batch_mode);
        assert!(this.sidebar_batch_runtime_id.is_none());
    });
}

#[gpui::test]
fn phase4_five_runtime_hundred_session_projection_cache_isolation_and_skip_bounds(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, _cx| {
        // Seed 5 runtimes × 100 sessions (5 projects × 20 sessions each = 500 sessions total).
        let runtime_ids = (0..5)
            .map(|idx| format!("bench-rt-{idx}"))
            .collect::<Vec<_>>();
        for (rt_idx, rt_id) in runtime_ids.iter().enumerate() {
            let mut projects = Vec::with_capacity(5);
            let mut workspaces = Vec::with_capacity(5);
            let mut sessions = Vec::with_capacity(100);
            for proj_idx in 0..5 {
                let project_id =
                    ProjectId::parse(format!("project_rt{rt_idx}_p{proj_idx}")).unwrap();
                let workspace_id =
                    vibex_core::WorkspaceId::parse(format!("workspace_rt{rt_idx}_p{proj_idx}"))
                        .unwrap();
                projects.push(SidebarProjectMirror {
                    id: project_id.clone(),
                    name: format!("Project {rt_idx}-{proj_idx}"),
                    root_path: format!("/srv/rt{rt_idx}/proj{proj_idx}"),
                });
                workspaces.push(crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: workspace_id.clone(),
                    project_id: project_id.clone(),
                    root_path: format!("/srv/rt{rt_idx}/proj{proj_idx}"),
                    branch: Some("main".to_string()),
                    is_worktree: false,
                });
                for sess_idx in 0..20 {
                    let ts = 10_000 + (proj_idx * 20 + sess_idx) as i64;
                    sessions.push(crate::sidebar_mirror::SidebarSessionMirror {
                        id: VibexSessionId::parse(format!(
                            "session_rt{rt_idx}_p{proj_idx}_s{sess_idx}"
                        ))
                        .unwrap(),
                        workspace_id: workspace_id.clone(),
                        project_id: project_id.clone(),
                        title: format!("Session {rt_idx}-{proj_idx}-{sess_idx}"),
                        agent_id: "codex".to_string(),
                        state: if sess_idx == 0 {
                            "running".to_string()
                        } else {
                            "idle".to_string()
                        },
                        created_at_ms: ts,
                        updated_at_ms: ts,
                        last_message_at_ms: Some(ts),
                        archived_at_ms: None,
                        deleted_at_ms: None,
                        needs_attention: false,
                        is_running: sess_idx == 0,
                    });
                }
            }
            this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
                runtime_id: rt_id.clone(),
                display_name: format!("Bench {rt_idx}"),
                is_live: true,
                synced_at_ms: Some(5_000),
                projects,
                workspaces,
                sessions,
                session_groups: Vec::new(),
                organization: None,
                attention_session_ids: BTreeSet::new(),
                running_session_count: 5,
                bot_managed_sessions: BTreeMap::new(),
                bot_created_session_ids: BTreeSet::new(),
            });
        }

        // First projection pass warms per-runtime caches for all 5 runtimes.
        let initial_rcs = runtime_ids
            .iter()
            .map(|rt_id| {
                let groups = this.sidebar_workspace_groups_for_runtime(rt_id, "");
                assert_eq!(groups.len(), 5);
                let total_sessions: usize = groups.iter().map(|g| g.compact_sessions.len()).sum();
                assert_eq!(total_sessions, 100);
                groups
            })
            .collect::<Vec<_>>();

        // Second read hits the cache with identical Rc pointers (zero recomputation).
        for (rt_id, expected_rc) in runtime_ids.iter().zip(initial_rcs.iter()) {
            let again = this.sidebar_workspace_groups_for_runtime(rt_id, "");
            assert!(
                Rc::ptr_eq(&again, expected_rc),
                "cached projection for {rt_id} should reuse the exact Rc on repeat reads"
            );
        }

        // Invalidating only bench-rt-2 leaves the other 4 runtimes' projection caches untouched.
        this.sidebar_store.invalidate_projection("bench-rt-2");
        assert!(this.sidebar_store.cached_projection("bench-rt-2").is_none());
        for (idx, (rt_id, expected_rc)) in runtime_ids.iter().zip(initial_rcs.iter()).enumerate() {
            let next = this.sidebar_workspace_groups_for_runtime(rt_id, "");
            if idx == 2 {
                assert!(
                    !Rc::ptr_eq(&next, expected_rc),
                    "invalidated runtime bench-rt-2 must rebuild its projection"
                );
            } else {
                assert!(
                    Rc::ptr_eq(&next, expected_rc),
                    "untouched runtime {rt_id} must keep its cached projection Rc"
                );
            }
        }
    });

    // Verify collapsed sections/projects skip subtree element construction and menus stay lazy.
    let source = crate::app::app_source();
    let grouped_body = source
        .split_once("    fn render_aggregated_sidebar_content(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    #[allow(clippy::too_many_arguments)]\n    fn build_aggregated_runtime_menu(",
            )
        })
        .map(|(body, _)| body)
        .expect("render_aggregated_sidebar_content should remain inspectable");
    assert!(grouped_body.contains("if !section.collapsed {"));
    assert!(grouped_body.contains(".dropdown_menu(move |menu, window, cx| {"));

    let project_body = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("render_sidebar_project should remain inspectable");
    assert!(project_body.contains(".when(!collapsed, |this| {"));
}

#[test]
fn remote_sidebar_merge_and_id_remapping_preserve_local_state() {
    let local = SidebarOrganizationState {
        show_bot_created_worktrees: true,
        ..Default::default()
    };

    let mut remote = SidebarOrganizationState::default();
    let folder_id = "folder-remote".to_string();
    assert!(remote.create_folder(folder_id.clone(), "Work", None, None));
    remote
        .placements
        .push(vibex_desktop_model::SidebarOrganizationPlacement {
            item: SidebarOrganizationItem::Project("proj-1".to_string()),
            parent_folder_id: Some(folder_id.clone()),
        });

    let merged = merge_remote_sidebar_organization_state(&local, &remote);
    assert!(merged.show_bot_created_worktrees);
    assert!(merged.folders.contains_key(&folder_id));
    assert_eq!(merged.placements.len(), 2);

    let mut rename = vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
        folder_id: "local-folder".to_string(),
        name: "Renamed".to_string(),
    };
    remap_remote_sidebar_folder_id(&mut rename, "local-folder", "server-folder");
    assert!(matches!(
        rename,
        vibex_core::RemoteSidebarOrganizationMutation::RenameFolder { folder_id, .. }
            if folder_id == "server-folder"
    ));

    let mut move_into = vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
        items: vec![vibex_core::RemoteSidebarItemRef {
            kind: vibex_core::RemoteSidebarItemKind::Project,
            id: "proj-1".to_string(),
        }],
        anchor: Some(vibex_core::RemoteSidebarItemRef {
            kind: vibex_core::RemoteSidebarItemKind::Folder,
            id: "local-folder".to_string(),
        }),
        position: vibex_core::RemoteSidebarDropPosition::Into,
        project_id: None,
    };
    remap_remote_sidebar_folder_id(&mut move_into, "local-folder", "server-folder");
    assert!(matches!(
        move_into,
        vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
            anchor: Some(vibex_core::RemoteSidebarItemRef { id, .. }),
            ..
        } if id == "server-folder"
    ));

    let mut rename_group = vibex_core::RemoteSidebarOrganizationMutation::RenameGroup {
        group_id: "local-group".to_string(),
        name: "Team".to_string(),
    };
    remap_remote_sidebar_group_id(&mut rename_group, "local-group", "server-group");
    assert!(matches!(
        rename_group,
        vibex_core::RemoteSidebarOrganizationMutation::RenameGroup { group_id, .. }
            if group_id == "server-group"
    ));
}

#[gpui::test]
fn serve_sidebar_organization_accepts_parked_local_rename_and_session_reorder(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        assert!(ui_state.sidebar.organization.create_folder(
            "folder-local",
            "Old Name",
            Some("project_local".to_string()),
            None,
        ));
        ui_state.sidebar.session_order = vec!["session_a".to_string(), "session_b".to_string()];
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let project_id = ProjectId::parse("project_local").unwrap();
        let workspace_id = vibex_core::WorkspaceId::parse("workspace_local").unwrap();
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            display_name: "Local".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: project_id.clone(),
                name: "Local Project".to_string(),
                root_path: "/tmp/local-project".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: workspace_id.clone(),
                project_id: project_id.clone(),
                root_path: "/tmp/local-project".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![
                SidebarSessionMirror {
                    id: VibexSessionId::parse("session_a").unwrap(),
                    workspace_id: workspace_id.clone(),
                    project_id: project_id.clone(),
                    title: "Session A".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 100,
                    updated_at_ms: 200,
                    last_message_at_ms: Some(200),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
                SidebarSessionMirror {
                    id: VibexSessionId::parse("session_b").unwrap(),
                    workspace_id: workspace_id.clone(),
                    project_id: project_id.clone(),
                    title: "Session B".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 150,
                    updated_at_ms: 250,
                    last_message_at_ms: Some(250),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
            ],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });
        // Park the local authority by switching the shell to a remote authority.
        this.activate_sidebar_authority("server:remote-b", cx);
        assert_eq!(this.ui_state.sidebar.active_authority(), "server:remote-b");

        // 1. Folder rename on parked LOCAL_AUTHORITY succeeds.
        let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
        this.serve_sidebar_organization(
            SidebarOrganizationRequest::Mutate {
                mutation: Box::new(
                    vibex_core::RemoteSidebarOrganizationMutation::RenameFolder {
                        folder_id: "folder-local".to_string(),
                        name: "Renamed On Parked".to_string(),
                    },
                ),
                expected_revision: None,
                reply: reply_tx,
            },
            cx,
        );
        let snapshot = reply_rx
            .try_recv()
            .expect("rename reply should be sent synchronously")
            .expect("parked folder rename should succeed");
        assert!(
            snapshot
                .folders
                .iter()
                .any(|f| f.id == "folder-local" && f.name == "Renamed On Parked")
        );
        assert_eq!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .organization
                .folder("folder-local")
                .map(|f| f.name.as_str()),
            Some("Renamed On Parked")
        );
        assert!(
            this.ui_state.sidebar.organization.folders.is_empty(),
            "displayed remote authority must stay isolated"
        );

        // 2. Session reorder on parked LOCAL_AUTHORITY persists session_order.
        let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
        this.serve_sidebar_organization(
            SidebarOrganizationRequest::Mutate {
                mutation: Box::new(vibex_core::RemoteSidebarOrganizationMutation::MoveItems {
                    items: vec![vibex_core::RemoteSidebarItemRef {
                        kind: vibex_core::RemoteSidebarItemKind::Session,
                        id: "session_b".to_string(),
                    }],
                    anchor: Some(vibex_core::RemoteSidebarItemRef {
                        kind: vibex_core::RemoteSidebarItemKind::Session,
                        id: "session_a".to_string(),
                    }),
                    position: vibex_core::RemoteSidebarDropPosition::Before,
                    project_id: Some("project_local".to_string()),
                }),
                expected_revision: None,
                reply: reply_tx,
            },
            cx,
        );
        let snapshot = reply_rx
            .try_recv()
            .expect("move reply should be sent synchronously")
            .expect("parked session reorder should succeed");
        assert_eq!(
            snapshot.session_order,
            vec!["session_b".to_string(), "session_a".to_string()]
        );
        assert!(snapshot.session_order_anchored_at_ms > 0);
        assert_eq!(
            this.ui_state
                .sidebar
                .arrangement_for(SidebarUiState::LOCAL_AUTHORITY)
                .session_order,
            vec!["session_b".to_string(), "session_a".to_string()]
        );

        // 3. Live-only queue mutations still refuse while parked.
        let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
        this.serve_sidebar_organization(
            SidebarOrganizationRequest::Mutate {
                mutation: Box::new(
                    vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                        session_id: "session_a".to_string(),
                        paused: true,
                    },
                ),
                expected_revision: None,
                reply: reply_tx,
            },
            cx,
        );
        let err = reply_rx
            .try_recv()
            .expect("queue mutation reply should be sent synchronously")
            .expect_err("live queue mutation must refuse while parked");
        assert_eq!(
            err.code,
            "remote_sidebar_organization_authority_not_displayed"
        );
    });
}

#[gpui::test]
fn remote_composer_queue_survives_authority_round_trip_and_isolates_local_persistence(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let local_session = VibexSessionId::parse("session_local_queue").unwrap();
    let remote_session = VibexSessionId::parse("session_remote_queue").unwrap();
    let runtime = SessionRuntimeSelection::agent_default(
        AgentId::parse("codex").unwrap(),
        vibex_core::AgentAuthContextId::new(),
    );

    workbench.update(cx, |this, cx| {
        this.composer_queue.push(ComposerQueueMessage {
            id: 1,
            session_id: local_session.clone(),
            desired_runtime: runtime.clone(),
            text: "local queued".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-local".to_string(),
        });
        this.composer_queue_serial = 1;
        this.persist_composer_queue();
        assert_eq!(this.ui_state.composer.queue.len(), 1);
        assert_eq!(this.ui_state.composer.queue[0].text, "local queued");

        this.activate_sidebar_authority("server:remote-1", cx);
        assert!(
            this.composer_queue.is_empty(),
            "switching to a remote authority must park the local queue instead of exposing it"
        );

        this.composer_queue.push(ComposerQueueMessage {
            id: 1,
            session_id: remote_session.clone(),
            desired_runtime: runtime.clone(),
            text: "remote queued".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: Some(1_900_000_000_000),
            mentions: Vec::new(),
            dispatch_key: "dispatch-remote".to_string(),
        });
        this.composer_queue_serial = 1;
        this.composer_queue_manual_session_ids
            .insert(remote_session.as_str().to_string());
        this.composer_queue_paused_session_ids
            .insert(remote_session.as_str().to_string());
        this.persist_composer_queue();
        assert_eq!(
            this.ui_state.composer.queue.len(),
            1,
            "remote authority queue mutations must not overwrite persisted local queue"
        );
        assert_eq!(this.ui_state.composer.queue[0].text, "local queued");

        let local_view = this.sidebar_organization_view_for(SidebarUiState::LOCAL_AUTHORITY);
        assert_eq!(local_view.queued_sends.len(), 1);
        assert_eq!(local_view.queued_sends[0].text, "local queued");
        assert!(local_view.manual_queue_session_ids.is_empty());

        // Switching back to local restores only local entries so local
        // session lookups can never see or delete the remote session's queue.
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        assert_eq!(this.composer_queue.len(), 1);
        assert_eq!(this.composer_queue[0].session_id, local_session);
        assert_eq!(this.composer_queue[0].text, "local queued");
        assert!(this.composer_queue_manual_session_ids.is_empty());

        // Switching back to the remote authority restores its full queue state.
        this.activate_sidebar_authority("server:remote-1", cx);
        assert_eq!(this.composer_queue.len(), 1);
        assert_eq!(this.composer_queue[0].session_id, remote_session);
        assert_eq!(this.composer_queue[0].text, "remote queued");
        assert_eq!(
            this.composer_queue[0].scheduled_at_ms,
            Some(1_900_000_000_000)
        );
        assert!(
            this.composer_queue_manual_session_ids
                .contains(remote_session.as_str())
        );
        assert!(
            this.composer_queue_paused_session_ids
                .contains(remote_session.as_str())
        );
    });
}

#[gpui::test]
fn remote_sidebar_snapshot_hydrates_queue_without_arrangement_and_keeps_unsynced_entries(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let session_a = VibexSessionId::parse("session_remote_a").unwrap();
    let runtime = SessionRuntimeSelection::agent_default(
        AgentId::parse("codex").unwrap(),
        vibex_core::AgentAuthContextId::new(),
    );

    workbench.update(cx, |this, cx| {
        this.activate_sidebar_authority("server:remote-2", cx);
        // Force the arrangement-skip branch (local has an arrangement,
        // remote snapshot has none) to verify queue hydration still runs.
        this.ui_state.sidebar.organization.create_folder(
            "folder_local",
            "Local Folder",
            None,
            None,
        );

        // Message 1 is optimistic/unsynced; message 2 was previously synced
        // and is absent from the next snapshot (dispatched on remote host).
        this.composer_queue.push(ComposerQueueMessage {
            id: 1,
            session_id: session_a.clone(),
            desired_runtime: runtime.clone(),
            text: "optimistic unsynced".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-opt".to_string(),
        });
        this.composer_queue.push(ComposerQueueMessage {
            id: 2,
            session_id: session_a.clone(),
            desired_runtime: runtime.clone(),
            text: "already sent remotely".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-sent".to_string(),
        });
        this.composer_queue_synced_remote_message_ids.insert(2);
        this.composer_queue_serial = 2;

        let snapshot = vibex_core::RemoteSidebarOrganizationSnapshot {
            revision: 42,
            queued_sends: vec![vibex_core::RemoteQueuedSend {
                message_id: 10,
                session_id: session_a.as_str().to_string(),
                text: "server queued".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                scheduled_at_ms: None,
                desired_runtime: Some(runtime.clone()),
            }],
            manual_queue_session_ids: vec![session_a.as_str().to_string()],
            ..Default::default()
        };
        this.apply_remote_sidebar_organization_snapshot(&snapshot);

        assert_eq!(this.composer_queue.len(), 2);
        assert_eq!(this.composer_queue[0].id, 10);
        assert_eq!(this.composer_queue[0].text, "server queued");
        assert_eq!(this.composer_queue[1].id, 1);
        assert_eq!(this.composer_queue[1].text, "optimistic unsynced");
        assert!(this.composer_queue_synced_remote_message_ids.contains(&10));
        assert!(!this.composer_queue_synced_remote_message_ids.contains(&1));
        assert!(!this.composer_queue_synced_remote_message_ids.contains(&2));
        assert!(
            this.composer_queue_manual_session_ids
                .contains(session_a.as_str())
        );

        // Once the optimistic message lands on the server under id 11,
        // reconciling pairs it in place without duplicating it.
        let snapshot_after_sync = vibex_core::RemoteSidebarOrganizationSnapshot {
            revision: 43,
            queued_sends: vec![
                vibex_core::RemoteQueuedSend {
                    message_id: 10,
                    session_id: session_a.as_str().to_string(),
                    text: "server queued".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    scheduled_at_ms: None,
                    desired_runtime: Some(runtime.clone()),
                },
                vibex_core::RemoteQueuedSend {
                    message_id: 11,
                    session_id: session_a.as_str().to_string(),
                    text: "optimistic unsynced".to_string(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    scheduled_at_ms: None,
                    desired_runtime: Some(runtime.clone()),
                },
            ],
            manual_queue_session_ids: vec![session_a.as_str().to_string()],
            ..Default::default()
        };
        this.apply_remote_sidebar_organization_snapshot(&snapshot_after_sync);

        assert_eq!(this.composer_queue.len(), 2);
        assert_eq!(this.composer_queue[0].id, 10);
        assert_eq!(this.composer_queue[1].id, 11);
        assert_eq!(this.composer_queue[1].dispatch_key, "dispatch-opt");
        assert!(this.composer_queue_synced_remote_message_ids.contains(&11));
    });
}

#[gpui::test]
fn apply_loaded_ui_state_restores_local_queue_when_saved_authority_is_remote(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let local_session = VibexSessionId::parse("session_boot_local").unwrap();
    let runtime = SessionRuntimeSelection::agent_default(
        AgentId::parse("codex").unwrap(),
        vibex_core::AgentAuthContextId::new(),
    );
    let mut loaded = DesktopUiStateV1::default();
    loaded.sidebar.switch_authority("server:last-remote");
    loaded
        .composer
        .queue
        .push(vibex_desktop_model::ComposerQueueEntry {
            id: 7,
            session_id: local_session.as_str().to_string(),
            desired_runtime: runtime,
            text: "persisted local message".to_string(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            command: None,
            scheduled_at_ms: None,
            dispatch_key: Some("dispatch-boot".to_string()),
        });

    workbench.update(cx, |this, cx| {
        this.apply_loaded_ui_state(loaded, cx);
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        assert_eq!(this.composer_queue.len(), 1);
        assert_eq!(this.composer_queue[0].id, 7);
        assert_eq!(this.composer_queue[0].session_id, local_session);
        assert_eq!(this.composer_queue[0].text, "persisted local message");
        assert!(
            !this
                .parked_composer_queues
                .get("server:last-remote")
                .is_some_and(|parked| !parked.queue.is_empty()),
            "persisted local queue must not leak into the previously active remote authority"
        );
    });
}

#[test]
fn remote_sidebar_queue_id_remapping_and_manual_override_preservation() {
    let mut edit = vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend {
        session_id: "session_1".to_string(),
        message_id: 3,
        text: "edited".to_string(),
        attachments: Vec::new(),
        mentions: Vec::new(),
    };
    remap_remote_sidebar_queued_message_id(&mut edit, 3, 19);
    assert!(matches!(
        edit,
        vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend { message_id: 19, .. }
    ));

    let mut moved = vibex_core::RemoteSidebarOrganizationMutation::MoveQueuedSend {
        session_id: "session_1".to_string(),
        message_id: 3,
        before_message_id: Some(4),
    };
    remap_remote_sidebar_queued_message_id(&mut moved, 3, 19);
    remap_remote_sidebar_queued_message_id(&mut moved, 4, 20);
    assert!(matches!(
        moved,
        vibex_core::RemoteSidebarOrganizationMutation::MoveQueuedSend {
            message_id: 19,
            before_message_id: Some(20),
            ..
        }
    ));

    let mut send_now = vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow {
        session_id: "session_1".to_string(),
        message_id: 3,
    };
    remap_remote_sidebar_queued_message_id(&mut send_now, 3, 19);
    assert!(matches!(
        send_now,
        vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow { message_id: 19, .. }
    ));

    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("load_agent_overview should remain inspectable");
    assert!(
        !overview.contains("this.composer_queue_manual_session_ids.clear();"),
        "routine overview refreshes must not wipe per-session manual queue overrides"
    );
}

#[test]
fn remote_manual_send_and_steer_sync_queue_removal_with_authority() {
    let source = crate::app::app_source();

    // Clicking the pre-send queue's Send button (`steer_composer_queue_message`)
    // on a remote authority that owns queue dispatch must delegate via
    // `SendQueuedSendNow` rather than dispatching locally and leaving the
    // remote authority's queue untouched.
    let steer = source
        .split_once("    fn steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_composer_queue_send_mode("))
        .map(|(body, _)| body)
        .expect("steer_composer_queue_message should remain inspectable");
    assert!(steer.contains("if self.remote_authority_dispatches_composer_queue()"));
    assert!(steer.contains("RemoteSidebarOrganizationMutation::SendQueuedSendNow"));

    // Any path that locally pops and dispatches or natively steers a queued
    // message while driving a remote runtime must always enqueue
    // `RemoveQueuedSend` — never gating it on `!remote_authority_dispatches_composer_queue()`.
    let explicit_dispatch = source
        .split_once("    fn dispatch_explicit_queue_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Whether the pre-send queue is still waiting")
        })
        .map(|(body, _)| body)
        .expect("dispatch_explicit_queue_message should remain inspectable");
    assert!(explicit_dispatch.contains("if self.remote_client.is_some() {"));
    assert!(explicit_dispatch.contains("RemoteSidebarOrganizationMutation::RemoveQueuedSend"));
    assert!(!explicit_dispatch.contains("!self.remote_authority_dispatches_composer_queue()"));

    let native_steer = source
        .split_once("    fn native_steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("native_steer_composer_queue_message should remain inspectable");
    assert!(native_steer.contains("if this.remote_client.is_some() {"));
    assert!(native_steer.contains("RemoteSidebarOrganizationMutation::RemoveQueuedSend"));
    assert!(!native_steer.contains("!this.remote_authority_dispatches_composer_queue()"));

    // If an overview refresh fetches a newer remote sidebar snapshot while a
    // sidebar mutation (such as `SendQueuedSendNow`) is in flight, it must
    // schedule a follow-up refresh rather than dropping the post-dispatch
    // queue update on the floor.
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("load_agent_overview should remain inspectable");
    assert!(overview.contains("mark_deferred_snapshot_refresh"));

    let drain = source
        .split_once("    fn drain_runtime_sidebar_mutations(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn refresh_runtime_sidebar_organization_snapshot(")
        })
        .map(|(body, _)| body)
        .expect("drain_runtime_sidebar_mutations should remain inspectable");
    assert!(drain.contains("take_deferred_snapshot_refresh"));
}

#[gpui::test]
fn remote_empty_queue_snapshot_clears_last_dispatched_queued_message(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let session = VibexSessionId::parse("session_remote_single_queued").unwrap();
    let runtime = SessionRuntimeSelection::agent_default(
        AgentId::parse("codex").unwrap(),
        vibex_core::AgentAuthContextId::new(),
    );

    workbench.update(cx, |this, cx| {
        this.activate_sidebar_authority("server:remote-single", cx);
        this.composer_queue.push(ComposerQueueMessage {
            id: 7,
            session_id: session.clone(),
            desired_runtime: runtime,
            text: "send me manually".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-single".to_string(),
        });
        this.composer_queue_synced_remote_message_ids.insert(7);
        this.composer_queue_serial = 7;

        // Once the remote authority dispatches the sole queued message and
        // publishes an empty queue snapshot, the local queue must become
        // empty so the pre-send queue surface disappears completely.
        let empty_snapshot = vibex_core::RemoteSidebarOrganizationSnapshot {
            revision: 44,
            queued_sends: Vec::new(),
            ..Default::default()
        };
        this.apply_remote_sidebar_organization_snapshot(&empty_snapshot);

        assert!(
            this.composer_queue.is_empty(),
            "dispatched last remote queued message must disappear from the pre-send queue"
        );
        assert!(this.composer_queue_synced_remote_message_ids.is_empty());
    });
}

#[test]
fn optimistic_user_message_confirms_remote_inlined_and_summary_image_attachments() {
    let user_item = |session_id: &VibexSessionId,
                     sequence: i64,
                     text: &str,
                     attachments: Vec<MessageAttachment>| {
        let payload = TimelinePayload::UserMessage(UserMessagePayload {
            text: text.into(),
            attachments,
            ..Default::default()
        });
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms: sequence * 10,
            source: TimelineSource::User,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        }
    };
    let session_id = VibexSessionId::parse("session_remote_image_optimistic").unwrap();
    let local_attachment = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: None,
        uri: Some("file:///home/user/clipboard-attachments/pasted-1.png".into()),
        inline_text_offset: Some(12),
    };
    let remote_inlined_attachment = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("data:image/png;base64,iVBORw0KGgo=".into()),
        inline_text_offset: Some(12),
    };
    let remote_summary_attachment = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(format!("{}0", vibex_core::INLINE_ATTACHMENT_URI_PREFIX)),
        inline_text_offset: Some(12),
    };

    let optimistic_local = OptimisticUserMessage {
        mentions: Vec::new(),
        session_id: session_id.clone(),
        message_idempotency_key: Some("gpui:remote:img:1".into()),
        item_id: TimelineItemId::new(),
        after_sequence: 4,
        submitted_at_ms: 100,
        text: "请帮我看下这个问题".into(),
        attachments: vec![local_attachment.clone()],
        provenance: vibex_core::MessageProvenance::HumanInput,
    };

    // Live event carries the `data:image/...` URI produced by
    // `inline_local_image_attachments`.
    let mut live_timeline = TimelineModel::default();
    live_timeline.replace_authoritative(
        session_id.clone(),
        [user_item(
            &session_id,
            5,
            "请帮我看下这个问题",
            vec![remote_inlined_attachment.clone()],
        )],
    );
    assert!(
        optimistic_local.projected_items(&live_timeline).is_none(),
        "remote live user message with inlined data URI must confirm local file:// optimistic row"
    );

    // `fetch_timeline_remote` rewrites `data:` URIs to `vibex-inline-attachment://{index}`.
    let mut summary_timeline = TimelineModel::default();
    summary_timeline.replace_authoritative(
        session_id.clone(),
        [user_item(
            &session_id,
            5,
            "请帮我看下这个问题",
            vec![remote_summary_attachment.clone()],
        )],
    );
    assert!(
        optimistic_local
            .projected_items(&summary_timeline)
            .is_none(),
        "remote summary user message with inline marker URI must confirm local file:// optimistic row"
    );

    // Remote-originated `PendingMessageSubmission` carries `data:` while
    // the summary page carries `vibex-inline-attachment://0`.
    let optimistic_from_pending = OptimisticUserMessage {
        attachments: vec![remote_inlined_attachment.clone()],
        ..optimistic_local.clone()
    };
    assert!(
        optimistic_from_pending
            .projected_items(&summary_timeline)
            .is_none(),
        "remote summary marker URI must confirm pending submission with data URI"
    );

    // Non-image file attachments with different URIs must remain distinct.
    let file_a = MessageAttachment {
        label: "notes.txt".into(),
        mime_type: Some("text/plain".into()),
        uri: Some("file:///tmp/a/notes.txt".into()),
        inline_text_offset: None,
    };
    let file_b = MessageAttachment {
        label: "notes.txt".into(),
        mime_type: Some("text/plain".into()),
        uri: Some("file:///tmp/b/notes.txt".into()),
        inline_text_offset: None,
    };
    assert!(!attachments_match_remote_authoritative(
        &[file_a],
        &[file_b]
    ));

    // Mismatched MIME or inline offset must not falsely match.
    let wrong_mime = MessageAttachment {
        mime_type: Some("image/jpeg".into()),
        ..remote_summary_attachment.clone()
    };
    let local_png_typed = MessageAttachment {
        mime_type: Some("image/png".into()),
        ..local_attachment
    };
    assert!(!attachments_match_remote_authoritative(
        &[local_png_typed],
        &[wrong_mime]
    ));
}

#[gpui::test]
fn reconcile_optimistic_user_message_and_remote_pending_submission_respect_borrowed_views(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let selected_session = VibexSessionId::parse("session_selected_view").unwrap();
    let background_session = VibexSessionId::parse("session_background_view").unwrap();
    let runtime = SessionRuntimeSelection::agent_default(
        AgentId::parse("codex").unwrap(),
        vibex_core::AgentAuthContextId::new(),
    );
    let local_img = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("file:///home/user/clipboard-attachments/shot.png".into()),
        inline_text_offset: Some(6),
    };
    let remote_data_img = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("data:image/png;base64,AAAA".into()),
        inline_text_offset: Some(6),
    };
    let remote_summary_img = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(format!("{}0", vibex_core::INLINE_ATTACHMENT_URI_PREFIX)),
        inline_text_offset: Some(6),
    };

    workbench.update(cx, |this, _cx| {
        this.selected_session_id = Some(selected_session.clone());
        this.install_optimistic_user_message(OptimisticUserMessage {
            mentions: Vec::new(),
            session_id: background_session.clone(),
            message_idempotency_key: Some("gpui:bg:1".into()),
            item_id: TimelineItemId::new(),
            after_sequence: 1,
            submitted_at_ms: 500,
            text: "看下这张图".into(),
            attachments: vec![local_img.clone()],
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        assert_eq!(
            this.optimistic_user_messages
                .get(background_session.as_str())
                .map(Vec::len),
            Some(1)
        );

        // Adopting the background session's authoritative timeline must
        // reconcile that background session's optimistic row even though
        // `selected_session_id` points elsewhere.
        let payload = TimelinePayload::UserMessage(UserMessagePayload {
            text: "看下这张图".into(),
            attachments: vec![remote_summary_img.clone()],
            ..Default::default()
        });
        this.adopt_session_view_timeline(
            background_session.clone(),
            vec![TimelineItem {
                id: TimelineItemId::new(),
                session_id: background_session.clone(),
                sequence: 2,
                timestamp_ms: 510,
                source: TimelineSource::User,
                kind: payload.kind(),
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Summary,
                payload,
            }],
        );
        assert!(
            !this
                .optimistic_user_messages
                .contains_key(background_session.as_str()),
            "background view adoption must retire its confirmed optimistic row"
        );

        // A stale `PendingMessageSubmission` arriving after the authoritative
        // row already landed must not re-install a duplicate optimistic row.
        let installed =
            this.apply_remote_pending_message_submission(vibex_core::PendingMessageSubmission {
                submission_id: vibex_core::MessageSubmissionId::new(),
                session_id: background_session.clone(),
                message_idempotency_key: "gpui:bg:1".into(),
                after_sequence: 1,
                submitted_at_ms: 500,
                text: "看下这张图".into(),
                attachments: vec![remote_data_img.clone()],
                mentions: Vec::new(),
                provenance: vibex_core::MessageProvenance::HumanInput,
            });
        assert!(
            !installed,
            "stale pending submission already confirmed in timeline must be ignored"
        );
        assert!(
            !this
                .optimistic_user_messages
                .contains_key(background_session.as_str())
        );
        assert!(
            !this
                .remote_pending_submission_keys
                .contains_key("gpui:bg:1")
        );

        // Unsynced remote composer queue entry with local `file://` image
        // must pair with the server snapshot's `data:` image without duplicating.
        this.composer_queue.push(ComposerQueueMessage {
            id: 1,
            session_id: background_session.clone(),
            desired_runtime: runtime.clone(),
            text: "排队带图消息".into(),
            attachments: vec![local_img],
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-img-1".into(),
        });
        let snapshot = vibex_core::RemoteSidebarOrganizationSnapshot {
            revision: 2,
            queued_sends: vec![vibex_core::RemoteQueuedSend {
                message_id: 42,
                session_id: background_session.as_str().to_string(),
                desired_runtime: Some(runtime),
                text: "排队带图消息".into(),
                attachments: vec![remote_data_img],
                mentions: Vec::new(),
                scheduled_at_ms: None,
            }],
            ..Default::default()
        };
        this.apply_remote_sidebar_organization_snapshot(&snapshot);
        assert_eq!(
            this.composer_queue.len(),
            1,
            "remote snapshot must pair local file:// image queue item instead of duplicating it"
        );
        assert_eq!(this.composer_queue[0].id, 42);
        assert!(this.composer_queue_synced_remote_message_ids.contains(&42));
    });
}

#[gpui::test]
fn finish_timeline_detail_hydrates_remote_host_local_images_in_active_and_parked_views(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");
    let active_session = VibexSessionId::parse("session_active_img_detail").unwrap();
    let parked_session = VibexSessionId::parse("session_parked_img_detail").unwrap();

    let make_host_item = |session_id: &VibexSessionId, seq: i64| {
        vibex_core::TimelineItem {
        id: vibex_core::TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence: seq,
        timestamp_ms: seq * 100,
        source: vibex_core::TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
            text: "看图".into(),
            attachments: vec![MessageAttachment {
                label: "粘贴的图片.png".into(),
                mime_type: None,
                uri: Some(
                    "file:///home/remote/.local/share/vibex/clipboard-attachments/clipboard-image-1.png"
                        .into(),
                ),
                inline_text_offset: Some(0),
            }],
            ..Default::default()
        }),
    }
    };

    let active_raw = make_host_item(&active_session, 1);
    let active_summary = active_raw.clone().into_remote_summary();
    let mut active_hydrated = active_raw;
    if let vibex_core::TimelinePayload::UserMessage(msg) = &mut active_hydrated.payload {
        msg.attachments[0].uri =
            Some("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==".into());
        msg.attachments[0].mime_type = Some("image/png".into());
    }

    let parked_raw = make_host_item(&parked_session, 1);
    let parked_summary = parked_raw.clone().into_remote_summary();
    let mut parked_hydrated = parked_raw;
    if let vibex_core::TimelinePayload::UserMessage(msg) = &mut parked_hydrated.payload {
        msg.attachments[0].uri =
            Some("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==".into());
        msg.attachments[0].mime_type = Some("image/png".into());
    }

    assert!(timeline_item_needs_inline_attachment_detail(
        &active_summary
    ));
    assert!(timeline_item_needs_inline_attachment_detail(
        &parked_summary
    ));

    let hydrated_attachment = workbench.update(cx, |this, cx| {
        this.selected_session_id = Some(active_session.clone());
        this.view_session_id = Some(active_session.clone());
        this.timeline.session_id = Some(active_session.clone());
        this.timeline.items = vec![active_summary.clone()];
        this.timeline.revision = 1;
        let generation = this.session_generation;

        let mut parked_view = SessionView::new(this.ui_state.session.content_width);
        parked_view.timeline.session_id = Some(parked_session.clone());
        parked_view.timeline.items = vec![parked_summary.clone()];
        parked_view.timeline.revision = 1;
        parked_view
            .timeline_detail_in_flight
            .insert("row-parked".into());
        this.session_views
            .insert(parked_session.as_str().to_string(), parked_view);

        // Active view receives hydrated detail.
        this.timeline_detail_in_flight.insert("row-active".into());
        this.finish_timeline_detail(
            "row-active",
            &active_session,
            generation,
            Ok(active_hydrated.clone()),
        );
        assert!(!this.timeline_detail_in_flight.contains("row-active"));
        assert!(this.timeline.items[0].has_complete_payload());
        let hydrated_attachment = match &this.timeline.items[0].payload {
            vibex_core::TimelinePayload::UserMessage(msg) => msg.attachments[0].clone(),
            _ => panic!("expected UserMessage"),
        };
        assert!(
            hydrated_attachment
                .uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("data:image/png;base64,"))
        );
        assert!(
            matches!(
                this.user_message_attachment_thumbnail(&hydrated_attachment, cx),
                Some(UserMessageThumbnailSource::Loading)
            ),
            "hydrated remote image must schedule off-UI-thread thumbnail decode"
        );

        // Parked group-pane view also receives hydrated detail while active_session stays selected.
        this.finish_timeline_detail(
            "row-parked",
            &parked_session,
            generation,
            Ok(parked_hydrated.clone()),
        );
        let parked = this
            .session_views
            .get(parked_session.as_str())
            .expect("parked view remains stored");
        assert!(!parked.timeline_detail_in_flight.contains("row-parked"));
        assert!(parked.timeline.items[0].has_complete_payload());
        let vibex_core::TimelinePayload::UserMessage(parked_msg) =
            &parked.timeline.items[0].payload
        else {
            panic!("expected UserMessage");
        };
        assert!(
            parked_msg.attachments[0]
                .uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("data:image/png;base64,"))
        );
        assert_eq!(this.view_session_id.as_ref(), Some(&active_session));
        hydrated_attachment
    });
    cx.run_until_parked();
    workbench.update(cx, |this, cx| {
        assert!(
            matches!(
                this.user_message_attachment_thumbnail(&hydrated_attachment, cx),
                Some(UserMessageThumbnailSource::Ready(_))
            ),
            "hydrated remote image thumbnail must finish decoding off the UI thread"
        );
    });
}

#[gpui::test]
fn remote_optimistic_user_message_survives_authority_switch_and_reconnect_round_trip(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        hint_layer::init(cx);
        cx.set_reduce_motion(true);
    });
    let offline = Arc::new(vibex_backend::DisconnectedBackend);
    let facade = BackendFacade::new(
        vibex_backend::BackendCapabilitySnapshot::disconnected_v1(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    );
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view = cx.new(|cx| {
            let mut view = VibexWorkbench::with_initial_state(None, ui_state, None, window, cx);
            view.backend = Some(facade);
            view
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");
    let tokio_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let remote_authority = "server:remote-optimistic-1";
    let session_id = VibexSessionId::parse("session_remote_optimistic_roundtrip").unwrap();
    let submit_key = "gpui:queued:remote-opt-1".to_string();

    workbench.update(cx, |this, cx| {
        this.activate_sidebar_authority(remote_authority, cx);
        this.selected_session_id = Some(session_id.clone());
        this.view_session_id = Some(session_id.clone());
        this.install_optimistic_user_message(OptimisticUserMessage {
            session_id: session_id.clone(),
            message_idempotency_key: Some(submit_key.clone()),
            item_id: TimelineItemId::new(),
            after_sequence: 0,
            submitted_at_ms: 1000,
            text: "刚刚发送的乐观消息".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        this.set_session_turn_pending(&session_id, true);
        this.pending_new_session_titles
            .insert(session_id.as_str().to_string(), "刚刚发送的乐观消息".into());
        this.rebuild_timeline_sizes();
        assert_eq!(this.conversation_turns_cached().len(), 1);

        // Switch away to local using the exact order `activate_local_runtime` uses:
        // `reset_authority_state` runs BEFORE `activate_sidebar_authority`.
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        assert!(
            this.optimistic_user_messages.is_empty(),
            "local authority must not inherit remote optimistic rows"
        );
        assert!(this.pending_agent_turn_session_ids.is_empty());
        assert!(this.pending_new_session_titles.is_empty());
        assert!(
            this.parked_optimistic_submissions
                .contains_key(remote_authority),
            "remote optimistic rows must be parked under the remote authority"
        );

        // Switch back to the remote authority using the exact order `install_remote_client`
        // uses: `reset_authority_state` runs BEFORE `activate_sidebar_authority`.
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(remote_authority, cx);
        assert_eq!(
            this.optimistic_user_messages
                .get(session_id.as_str())
                .map(Vec::len),
            Some(1),
            "switching back to remote must restore parked optimistic user messages"
        );
        assert!(
            this.pending_agent_turn_session_ids
                .contains(session_id.as_str())
        );
        assert_eq!(
            this.pending_new_session_titles
                .get(session_id.as_str())
                .map(String::as_str),
            Some("刚刚发送的乐观消息")
        );

        // Selecting the session must immediately project the optimistic user message.
        this.select_session_with_history(session_id.clone(), false, cx);
        assert!(
            !this.agent_loading,
            "pending optimistic row should render immediately without a blank loader"
        );
        assert_eq!(this.conversation_turns_cached().len(), 1);
        assert_eq!(this.conversation_turns_render_cache.borrow().len(), 1);

        // An intermediate empty remote timeline install (before the server persists the
        // authoritative UserMessage) followed by `rebuild_timeline_sizes` must keep the
        // optimistic user message rendered in both caches.
        let updates = this.begin_timeline_load();
        let empty_prepared = tokio_rt
            .block_on(timeline_loading::PreparedTimeline::prepare(
                session_id.clone(),
                Vec::new(),
                Some(AgentSessionState::Idle),
                true,
                ReasoningDisplayMode::LatestAtBottom,
            ))
            .expect("prepare empty remote timeline");
        assert!(matches!(
            this.install_prepared_timeline(empty_prepared, &mut updates.borrow_mut()),
            timeline_loading::TimelineInstall::Installed
        ));
        this.rebuild_timeline_sizes();
        {
            let rendered = this.conversation_turns_render_cache.borrow();
            assert_eq!(
                rendered.len(),
                1,
                "remote timeline install must keep pending optimistic user message visible"
            );
            assert_eq!(
                rendered[0].user_row.as_ref().map(|row| row.body.as_str()),
                Some("刚刚发送的乐观消息")
            );
        }

        // Same-authority reconnect (`reset_authority_state` then `activate_sidebar_authority`
        // with the same authority) must also restore the optimistic user message.
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(remote_authority, cx);
        assert_eq!(
            this.optimistic_user_messages
                .get(session_id.as_str())
                .map(Vec::len),
            Some(1),
            "same-authority reconnect must restore parked optimistic user messages"
        );

        // Once the authoritative UserMessage lands, the optimistic row retires cleanly.
        this.select_session_with_history(session_id.clone(), false, cx);
        let updates = this.begin_timeline_load();
        let authoritative_item = vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence: 1,
            timestamp_ms: 1050,
            source: vibex_core::TimelineSource::User,
            kind: vibex_core::TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
                text: "刚刚发送的乐观消息".into(),
                ..Default::default()
            }),
        };
        let authoritative_prepared = tokio_rt
            .block_on(timeline_loading::PreparedTimeline::prepare(
                session_id.clone(),
                vec![authoritative_item],
                Some(AgentSessionState::Running),
                true,
                ReasoningDisplayMode::LatestAtBottom,
            ))
            .expect("prepare authoritative remote timeline");
        assert!(matches!(
            this.install_prepared_timeline(authoritative_prepared, &mut updates.borrow_mut()),
            timeline_loading::TimelineInstall::Installed
        ));
        this.rebuild_timeline_sizes();
        assert!(
            !this
                .optimistic_user_messages
                .contains_key(session_id.as_str()),
            "authoritative UserMessage must retire the optimistic user message"
        );
        assert_eq!(this.conversation_turns_render_cache.borrow().len(), 1);

        // Detached completion while parked on another authority settles the parked row so
        // it cannot reappear as a stale ghost when switching back.
        let stale_key = "gpui:queued:remote-opt-2".to_string();
        this.install_optimistic_user_message(OptimisticUserMessage {
            session_id: session_id.clone(),
            message_idempotency_key: Some(stale_key.clone()),
            item_id: TimelineItemId::new(),
            after_sequence: 1,
            submitted_at_ms: 2000,
            text: "后台完成的乐观消息".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        this.set_session_turn_pending(&session_id, true);
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        this.settle_parked_optimistic_submission(remote_authority, &session_id, &stale_key);
        assert!(
            !this
                .parked_optimistic_submissions
                .contains_key(remote_authority)
                || this
                    .parked_optimistic_submissions
                    .get(remote_authority)
                    .is_some_and(|parked| {
                        !parked
                            .optimistic_user_messages
                            .contains_key(session_id.as_str())
                            && !parked
                                .pending_agent_turn_session_ids
                                .contains(session_id.as_str())
                    }),
            "settling a parked remote submission must clear both optimistic row and pending turn"
        );
    });
}

#[gpui::test]
fn remote_optimistic_user_message_survives_same_authority_session_switch_and_remote_timeline_install(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        hint_layer::init(cx);
        cx.set_reduce_motion(true);
    });
    let offline = Arc::new(vibex_backend::DisconnectedBackend);
    let facade = BackendFacade::new(
        vibex_backend::BackendCapabilitySnapshot::disconnected_v1(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    );
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view = cx.new(|cx| {
            let mut view = VibexWorkbench::with_initial_state(None, ui_state, None, window, cx);
            view.backend = Some(facade);
            view
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");
    let tokio_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let session_a = VibexSessionId::parse("session_remote_switch_a").unwrap();
    let session_b = VibexSessionId::parse("session_remote_switch_b").unwrap();

    workbench.update(cx, |this, cx| {
        this.activate_sidebar_authority("server:remote-switch-1", cx);
        this.selected_session_id = Some(session_a.clone());
        this.view_session_id = Some(session_a.clone());
        this.timeline.session_id = Some(session_a.clone());
        this.timeline.items = vec![vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: session_a.clone(),
            sequence: 1,
            timestamp_ms: 100,
            source: vibex_core::TimelineSource::User,
            kind: vibex_core::TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
                text: "旧消息".into(),
                ..Default::default()
            }),
        }];
        this.timeline.revision = 1;

        this.install_optimistic_user_message(OptimisticUserMessage {
            session_id: session_a.clone(),
            message_idempotency_key: Some("gpui:queued:switch-a".into()),
            item_id: TimelineItemId::new(),
            after_sequence: 1,
            submitted_at_ms: 200,
            text: "切走再切回不能消失".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        this.rebuild_timeline_sizes();
        let generation_before_switch = this.session_generation;
        assert_eq!(this.conversation_turns_render_cache.borrow().len(), 2);

        // Switch Session A -> Session B -> Session A within the same remote instance.
        this.select_session_with_history(session_b.clone(), false, cx);
        this.select_session_with_history(session_a.clone(), false, cx);
        assert!(this.session_generation > generation_before_switch);
        assert_eq!(
            this.optimistic_user_messages
                .get(session_a.as_str())
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(this.conversation_turns_cached().len(), 2);
        {
            let rendered = this.conversation_turns_render_cache.borrow();
            assert_eq!(rendered.len(), 2);
            assert_eq!(
                rendered[1].user_row.as_ref().map(|row| row.body.as_str()),
                Some("切走再切回不能消失")
            );
        }

        // Not paginated past send sequence while seq 1 is still in the window.
        assert!(!this.session_view_has_paginated_past(&session_a, 1));

        // Remote timeline reload returning only sequence 1 + rebuild_timeline_sizes must
        // keep the optimistic message visible until sequence 2 arrives.
        let updates = this.begin_timeline_load();
        let unchanged_prepared = tokio_rt
            .block_on(timeline_loading::PreparedTimeline::prepare(
                session_a.clone(),
                this.timeline.items.clone(),
                Some(AgentSessionState::Running),
                true,
                ReasoningDisplayMode::LatestAtBottom,
            ))
            .expect("prepare pre-confirmation timeline");
        assert!(matches!(
            this.install_prepared_timeline(unchanged_prepared, &mut updates.borrow_mut()),
            timeline_loading::TimelineInstall::Installed
        ));
        this.rebuild_timeline_sizes();
        {
            let rendered = this.conversation_turns_render_cache.borrow();
            assert_eq!(rendered.len(), 2);
            assert_eq!(
                rendered[1].user_row.as_ref().map(|row| row.body.as_str()),
                Some("切走再切回不能消失")
            );
        }

        // Only a paginated window whose oldest item is strictly newer than after_sequence
        // reports `session_view_has_paginated_past == true`.
        this.timeline_has_older = true;
        this.timeline.items[0].sequence = 5;
        assert!(this.session_view_has_paginated_past(&session_a, 1));
    });

    let source = crate::app::app_source();
    let dispatch_remote_start = source
        .find("fn dispatch_composer_message_remote(")
        .expect("dispatch_composer_message_remote exists");
    let dispatch_remote_end = source[dispatch_remote_start..]
        .find("fn dispatch_composer_message(")
        .map(|offset| dispatch_remote_start + offset)
        .expect("dispatch_composer_message follows dispatch_composer_message_remote");
    let dispatch_remote = &source[dispatch_remote_start..dispatch_remote_end];
    assert!(
        !dispatch_remote.contains("!active_for_optimistic"),
        "dispatch_composer_message_remote must not discard optimistic user messages on session switch"
    );
    assert!(
        dispatch_remote.contains(
            "this.session_view_has_paginated_past(&submitted_session_id, after_sequence)"
        ),
        "dispatch_composer_message_remote should only discard completed optimistic rows when paginated past"
    );

    let load_remote_start = source
        .find("fn load_agent_session_timeline_remote(")
        .expect("load_agent_session_timeline_remote exists");
    let load_remote_end = source[load_remote_start..]
        .find("fn load_agent_session_timeline(")
        .map(|offset| load_remote_start + offset)
        .expect("load_agent_session_timeline follows load_agent_session_timeline_remote");
    let load_remote = &source[load_remote_start..load_remote_end];
    assert!(
        load_remote.contains("this.rebuild_timeline_sizes();"),
        "load_agent_session_timeline_remote must rebuild timeline sizes after install_prepared_timeline"
    );
}

#[gpui::test]
fn settled_optimistic_user_messages_retire_on_paginated_and_post_settlement_loads(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        hint_layer::init(cx);
        cx.set_reduce_motion(true);
    });
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");
    let tokio_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let session_id = VibexSessionId::parse("session_paginated_settled_optimistic").unwrap();
    let make_user_item = |sequence: i64, text: &str| vibex_core::TimelineItem {
        id: vibex_core::TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: sequence * 100,
        source: vibex_core::TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::UserMessage(UserMessagePayload {
            text: text.into(),
            ..Default::default()
        }),
    };
    let make_assistant_item = |sequence: i64, text: &str| vibex_core::TimelineItem {
        id: vibex_core::TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: sequence * 100,
        source: vibex_core::TimelineSource::Agent,
        kind: vibex_core::TimelineItemKind::AgentMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
            text: text.into(),
            is_final: true,
        }),
    };

    workbench.update(cx, |this, _cx| {
        this.selected_session_id = Some(session_id.clone());
        this.view_session_id = Some(session_id.clone());
        this.timeline.session_id = Some(session_id.clone());
        this.timeline.items = vec![make_user_item(10, "较早的对话")];
        this.timeline.revision = 1;

        // 1. A locally installed queued message (not in `remote_pending_submission_keys`)
        //    settles via `MessageSubmissionLiveEvent::Settled(Completed)` while the loaded
        //    window is still at sequence 10.
        let settled_item_id = TimelineItemId::new();
        this.install_optimistic_user_message(OptimisticUserMessage {
            session_id: session_id.clone(),
            message_idempotency_key: Some("gpui:queued:mobile-1".into()),
            item_id: settled_item_id.clone(),
            after_sequence: 10,
            submitted_at_ms: 1100,
            text: "移动端发送的队列消息".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        // Also keep an unsettled (e.g. refused) optimistic row to verify it is not dropped.
        let unsettled_item_id = TimelineItemId::new();
        this.install_optimistic_user_message(OptimisticUserMessage {
            session_id: session_id.clone(),
            message_idempotency_key: Some("gpui:failed:refused-1".into()),
            item_id: unsettled_item_id.clone(),
            after_sequence: 10,
            submitted_at_ms: 1150,
            text: "发送失败保留的消息".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });

        // Completed settlement marks the local optimistic row settled without flickering it
        // away before the newer timeline window lands.
        assert!(!this.settle_remote_pending_message_submission(
            &session_id,
            "gpui:queued:mobile-1",
            MessageSubmissionStatus::Completed,
        ));
        assert!(
            this.settled_optimistic_item_epochs
                .contains_key(&settled_item_id)
        );
        assert_eq!(
            this.optimistic_user_messages
                .get(session_id.as_str())
                .map(Vec::len),
            Some(2)
        );

        // When the desktop later reloads only the newest paginated window (seqs 200..201),
        // the settled mobile row must retire instead of stacking as a ghost turn at the
        // bottom, while the unsettled/refused row stays visible.
        let paginated_updates = this.begin_timeline_load();
        let paginated_prepared = tokio_rt
            .block_on(timeline_loading::PreparedTimeline::prepare_with_older(
                session_id.clone(),
                vec![
                    make_user_item(200, "最新一轮提问"),
                    make_assistant_item(201, "最新一轮回复"),
                ],
                true,
                false,
                None,
                None,
                Some(AgentSessionState::Idle),
                false,
                ReasoningDisplayMode::LatestAtBottom,
            ))
            .expect("prepare paginated timeline");
        assert!(matches!(
            this.install_prepared_timeline(paginated_prepared, &mut paginated_updates.borrow_mut()),
            timeline_loading::TimelineInstall::Installed
        ));
        this.rebuild_timeline_sizes();

        let remaining = this
            .optimistic_user_messages
            .get(session_id.as_str())
            .expect("unsettled refused row should remain");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].item_id, unsettled_item_id);
        assert!(
            !this
                .settled_optimistic_item_epochs
                .contains_key(&settled_item_id)
        );

        // Remote pending projections older than the paginated window must also be skipped.
        assert!(!this.apply_remote_pending_message_submission(
            vibex_core::PendingMessageSubmission {
                submission_id: vibex_core::MessageSubmissionId::new(),
                session_id: session_id.clone(),
                message_idempotency_key: "remote:stale:older".into(),
                after_sequence: 50,
                submitted_at_ms: 5000,
                text: "早已被分页越过的远端待发送消息".into(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                provenance: vibex_core::MessageProvenance::HumanInput,
            }
        ));

        // 2. Epoch fencing: a stale unpaginated read started BEFORE settlement must not drop
        //    a row that settled while the read was in flight, whereas a read started AFTER
        //    settlement must retire it cleanly.
        this.discard_optimistic_user_message(&session_id, "gpui:failed:refused-1");
        let in_flight_item_id = TimelineItemId::new();
        this.install_optimistic_user_message(OptimisticUserMessage {
            session_id: session_id.clone(),
            message_idempotency_key: Some("gpui:in-flight:2".into()),
            item_id: in_flight_item_id.clone(),
            after_sequence: 201,
            submitted_at_ms: 20_200,
            text: "刚发出去的消息".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            provenance: vibex_core::MessageProvenance::HumanInput,
        });

        let stale_updates = this.begin_timeline_load();
        assert!(!this.mark_optimistic_user_message_settled(&session_id, "gpui:in-flight:2"));
        let stale_prepared = tokio_rt
            .block_on(timeline_loading::PreparedTimeline::prepare(
                session_id.clone(),
                vec![
                    make_user_item(200, "最新一轮提问"),
                    make_assistant_item(201, "最新一轮回复"),
                ],
                Some(AgentSessionState::Idle),
                false,
                ReasoningDisplayMode::LatestAtBottom,
            ))
            .expect("prepare stale unpaginated timeline");
        assert!(matches!(
            this.install_prepared_timeline(stale_prepared, &mut stale_updates.borrow_mut()),
            timeline_loading::TimelineInstall::Installed
        ));
        assert_eq!(
            this.optimistic_user_messages
                .get(session_id.as_str())
                .map(Vec::len),
            Some(1),
            "a stale read started before settlement must preserve the newly settled row"
        );

        let post_settle_updates = this.begin_timeline_load();
        let post_settle_prepared = tokio_rt
            .block_on(timeline_loading::PreparedTimeline::prepare(
                session_id.clone(),
                vec![
                    make_user_item(200, "最新一轮提问"),
                    make_assistant_item(201, "最新一轮回复"),
                ],
                Some(AgentSessionState::Idle),
                false,
                ReasoningDisplayMode::LatestAtBottom,
            ))
            .expect("prepare post-settlement timeline");
        assert!(matches!(
            this.install_prepared_timeline(
                post_settle_prepared,
                &mut post_settle_updates.borrow_mut()
            ),
            timeline_loading::TimelineInstall::Installed
        ));
        assert!(
            !this
                .optimistic_user_messages
                .contains_key(session_id.as_str()),
            "a load started after settlement must retire the settled optimistic row"
        );
        assert!(
            !this
                .settled_optimistic_item_epochs
                .contains_key(&in_flight_item_id)
        );
    });
}

#[test]
fn merge_remote_queued_attachments_preserves_local_file_and_adopts_remote_edits() {
    let client_home = tempfile::tempdir().expect("temp client home");
    let bucket = client_home.path().join("clipboard-attachments");
    std::fs::create_dir_all(&bucket).expect("create clipboard-attachments");
    let local_file = bucket.join("clipboard-image-aaa111.png");
    std::fs::write(&local_file, b"\x89PNG\r\n\x1a\nfake-png").expect("write local file");
    let local_uri = format!("file://{}", local_file.to_string_lossy());

    let local_att = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(local_uri.clone()),
        inline_text_offset: Some(0),
    };
    let remote_same_digest = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(
            "file:///nonexistent-remote-host/.vibex/clipboard-attachments/clipboard-image-aaa111.png"
                .into(),
        ),
        inline_text_offset: Some(0),
    };
    let remote_data = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("data:image/png;base64,iVBORw0KGgo=".into()),
        inline_text_offset: Some(0),
    };
    let remote_replaced_digest = MessageAttachment {
        label: "粘贴的图片.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(
            "file:///nonexistent-remote-host/.vibex/clipboard-attachments/clipboard-image-bbb222.png"
                .into(),
        ),
        inline_text_offset: Some(0),
    };

    assert!(attachments_match_remote_authoritative(
        std::slice::from_ref(&local_att),
        std::slice::from_ref(&remote_same_digest),
    ));
    assert!(!attachments_match_remote_authoritative(
        std::slice::from_ref(&local_att),
        std::slice::from_ref(&remote_replaced_digest),
    ));

    let merged_materialized = merge_remote_queued_attachments(
        std::slice::from_ref(&local_att),
        std::slice::from_ref(&remote_same_digest),
    );
    assert_eq!(
        merged_materialized[0].uri.as_deref(),
        Some(local_uri.as_str()),
        "originating client keeps readable local path when remote host materialized the same digest"
    );

    let merged_data = merge_remote_queued_attachments(
        std::slice::from_ref(&local_att),
        std::slice::from_ref(&remote_data),
    );
    assert_eq!(
        merged_data[0].uri.as_deref(),
        Some(local_uri.as_str()),
        "originating client keeps readable local path when remote snapshot carries inline data URI"
    );

    let merged_replaced = merge_remote_queued_attachments(
        std::slice::from_ref(&local_att),
        std::slice::from_ref(&remote_replaced_digest),
    );
    assert_eq!(
        merged_replaced[0].uri, remote_replaced_digest.uri,
        "different remote clipboard image digest must replace stale local attachment"
    );

    let adopted_from_remote =
        merge_remote_queued_attachments(&[], std::slice::from_ref(&remote_same_digest));
    assert_eq!(
        adopted_from_remote[0].uri, remote_same_digest.uri,
        "client without local copy adopts remote host file:// path"
    );
}

#[gpui::test]
fn begin_composer_queue_edit_preserves_inline_data_image_attachments(
    cx: &mut gpui::TestAppContext,
) {
    struct QueueDataImageProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for QueueDataImageProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let home = tempfile::tempdir().expect("temp home");
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        QueueDataImageProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    let selection = SessionRuntimeSelection::provider(
        AgentId::parse("agent-edit").unwrap(),
        vibex_core::ProviderProfileId::parse("provider_edit").unwrap(),
        "model-edit",
    );
    let session_id = VibexSessionId::parse("session_queue_edit_data_img").unwrap();
    let mut png_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    png_bytes.extend((0..5_000).map(|idx| (idx % 251) as u8));
    let data_uri = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&png_bytes)
    );
    assert!(data_uri.len() > 4_096);

    workbench.update_in(cx, |workbench: &mut VibexWorkbench, window, cx| {
        workbench.config = Some(vibex_desktop_runtime::DesktopRuntimeConfig::isolated_test(
            home.path(),
        ));
        workbench.composer_queue = vec![ComposerQueueMessage {
            id: 11,
            session_id: session_id.clone(),
            desired_runtime: selection.clone(),
            text: "请看这张图".into(),
            attachments: vec![MessageAttachment {
                label: "粘贴的图片.png".into(),
                mime_type: Some("image/png".into()),
                uri: Some(data_uri),
                inline_text_offset: Some(0),
            }],
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: mint_composer_queue_dispatch_key(),
        }];
        workbench.view_session_id = Some(session_id.clone());

        workbench.begin_composer_queue_edit(11, window, cx);
        assert_eq!(workbench.composer_attachments.len(), 1);
        let materialized_path = workbench.composer_attachments[0]
            .attachment
            .path
            .clone()
            .expect("data:image/ attachment must materialize to a local path during queue edit");
        assert_eq!(
            std::fs::read(&materialized_path).expect("materialized image readable"),
            png_bytes
        );

        assert!(workbench.submit_edited_composer_queue_message(
            ComposerQueueEditInComposer { message_id: 11 },
            window,
            cx,
        ));
        assert_eq!(workbench.composer_queue.len(), 1);
        assert_eq!(workbench.composer_queue[0].attachments.len(), 1);
        let saved_uri = workbench.composer_queue[0].attachments[0]
            .uri
            .as_deref()
            .expect("edited queued message must preserve image attachment URI");
        assert_eq!(saved_uri, format!("file://{materialized_path}"));
    });
}

#[test]
fn vibex_message_composer_insertion_materializes_data_image_attachments() {
    let bucket = tempfile::tempdir().expect("temp clipboard bucket");
    let mut png_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    png_bytes.extend((0..256).map(|idx| (idx % 251) as u8));
    let data_uri = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&png_bytes)
    );
    let attachment = MessageAttachment {
        label: "remote-shot.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(data_uri),
        inline_text_offset: Some(6),
    };

    let (insertion, inline_attachments, serial) = vibex_message_composer_insertion_in(
        "check this",
        std::slice::from_ref(&attachment),
        4,
        Some(bucket.path()),
    )
    .expect("data:image/ clipboard attachment should materialize into composer insertion");
    assert_eq!(serial, 5);
    assert_eq!(inline_attachments.len(), 1);
    let local_path = inline_attachments[0]
        .attachment
        .path
        .as_deref()
        .expect("materialized clipboard attachment should have a local path");
    assert_eq!(
        std::fs::read(local_path).expect("materialized file should be readable"),
        png_bytes
    );
    let (round_trip_text, round_trip_attachments) =
        composer_submission_payload(&insertion, &inline_attachments);
    assert_eq!(round_trip_text, "check this");
    assert_eq!(round_trip_attachments.len(), 1);
    assert_eq!(
        round_trip_attachments[0].uri.as_deref(),
        Some(format!("file://{local_path}").as_str())
    );
    assert_eq!(round_trip_attachments[0].inline_text_offset, Some(6));
}

#[gpui::test]
fn open_message_attachment_preview_materializes_data_image_attachment(
    cx: &mut gpui::TestAppContext,
) {
    struct QueuePreviewProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for QueuePreviewProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let home = tempfile::tempdir().expect("temp home");
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        QueuePreviewProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    let mut png_bytes = Vec::new();
    image::DynamicImage::new_rgba8(2, 2)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .expect("encode 2x2 png");
    let data_uri = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&png_bytes)
    );
    let attachment = MessageAttachment {
        label: "queued-remote.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some(data_uri),
        inline_text_offset: Some(0),
    };

    workbench.update_in(cx, |workbench: &mut VibexWorkbench, window, cx| {
        workbench.config = Some(vibex_desktop_runtime::DesktopRuntimeConfig::isolated_test(
            home.path(),
        ));
        workbench.open_message_attachment_preview(attachment, window, cx);
        let preview = workbench
            .attachment_image_preview
            .as_ref()
            .expect("data:image/ queued attachment should open preview");
        assert_eq!(preview.attachment.label, "queued-remote.png");
        let preview_path = preview
            .attachment
            .path
            .as_deref()
            .expect("preview should point at materialized local file");
        assert_eq!(
            std::fs::read(preview_path).expect("preview file should exist"),
            png_bytes
        );
        assert!(workbench.agent_error.is_none());
    });
}

#[test]
fn remote_scheduled_new_session_and_catalog_concurrency_invariants() {
    let source = crate::app::app_source();

    let sync_unsynced = source
        .split_once("    fn sync_unsynced_remote_composer_queue_messages(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn apply_remote_sidebar_organization_snapshot(")
        })
        .map(|(body, _)| body)
        .expect("sync_unsynced_remote_composer_queue_messages should remain inspectable");
    assert!(sync_unsynced.contains("pending_new_session"));

    let session_ready = source
        .split_once("\n                    NewSessionCreateSignal::SessionReady(\n")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n                    NewSessionCreateSignal::InitialTurnInterruptSettled(",
            )
        })
        .map(|(body, _)| body)
        .expect("SessionReady handler should remain inspectable");
    assert!(session_ready.contains("this.sync_unsynced_remote_composer_queue_messages(cx);"));

    let queue_chip = source
        .split_once("    fn render_composer_queue_attachment_chip(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_queue_inline_content("))
        .map(|(body, _)| body)
        .expect("render_composer_queue_attachment_chip should remain inspectable");
    assert!(queue_chip.contains("this.open_message_attachment_preview("));

    let configured_catalog = source
        .split_once("    fn load_agent_configured_catalog(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_overview("))
        .map(|(body, _)| body)
        .expect("load_agent_configured_catalog should remain inspectable");
    assert!(configured_catalog.contains("remote_rpc_concurrency_limit"));
}

#[test]
fn git_conflict_agent_button_opens_prefilled_new_session_without_auto_sending() {
    let source = crate::app::app_source();
    assert!(source.contains("CodeWorkbenchEvent::OpenNewSessionWithPrompt {"));
    assert!(source.contains("this.open_new_session_with_prompt("));

    let helper = source
        .split_once("    fn open_new_session_with_prompt(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_pending_new_session("))
        .map(|(body, _)| body)
        .expect("open_new_session_with_prompt should remain inspectable");
    assert!(helper.contains("NewSessionOpenTarget::Workspace"));
    assert!(helper.contains("self.open_new_session(target, window, cx);"));
    assert!(helper.contains("input.set_value(prompt, window, cx);"));
    assert!(helper.contains("input.focus(window, cx);"));
    assert!(!helper.contains("submit_new_session"));
}

#[gpui::test]
fn focal_switch_preserves_mirrored_sidebar_projection_and_organization_while_loading(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let project_id = ProjectId::parse("project_remote_switch").unwrap();
        let workspace_id = vibex_core::WorkspaceId::parse("workspace_remote_switch").unwrap();
        let session_id = VibexSessionId::parse("session_remote_switch").unwrap();
        let temp_project_id = ProjectId::parse("project_remote_temporary").unwrap();
        let temp_workspace_id =
            vibex_core::WorkspaceId::parse("workspace_remote_temporary").unwrap();
        let temp_session_id = VibexSessionId::parse("session_remote_temporary").unwrap();
        let temp_project_record = ProjectRecord {
            id: temp_project_id.clone(),
            name: "sessions".to_string(),
            root_path: "/srv/tmp/vibex/sessions".to_string(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        assert!(temp_project_record.is_temporary());
        let expected_temp_appearance = sidebar_project_default_appearance(&temp_project_record);
        assert_ne!(
            expected_temp_appearance,
            SidebarProjectAppearance::default(),
            "temporary session project must use a distinct default appearance (green Sparkles)"
        );
        let mut mirrored_project_appearances = BTreeMap::new();
        mirrored_project_appearances.insert(
            project_id.as_str().to_string(),
            vibex_core::RemoteSidebarProjectAppearance {
                logo: "rocket".to_string(),
                color: "blue".to_string(),
                custom_logo_file: None,
            },
        );

        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-b".to_string(),
            display_name: "Remote B".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![
                SidebarProjectMirror {
                    id: project_id.clone(),
                    name: "Remote Project".to_string(),
                    root_path: "/srv/remote-project".to_string(),
                },
                SidebarProjectMirror {
                    id: temp_project_id.clone(),
                    name: "sessions".to_string(),
                    root_path: "/srv/tmp/vibex/sessions".to_string(),
                },
            ],
            workspaces: vec![
                crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: workspace_id.clone(),
                    project_id: project_id.clone(),
                    root_path: "/srv/remote-project".to_string(),
                    branch: Some("main".to_string()),
                    is_worktree: false,
                },
                crate::sidebar_mirror::SidebarWorkspaceMirror {
                    id: temp_workspace_id.clone(),
                    project_id: temp_project_id.clone(),
                    root_path: "/srv/tmp/vibex/sessions".to_string(),
                    branch: None,
                    is_worktree: false,
                },
            ],
            sessions: vec![
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: session_id.clone(),
                    workspace_id: workspace_id.clone(),
                    project_id: project_id.clone(),
                    title: "Remote Session".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 100,
                    updated_at_ms: 200,
                    last_message_at_ms: Some(200),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
                crate::sidebar_mirror::SidebarSessionMirror {
                    id: temp_session_id.clone(),
                    workspace_id: temp_workspace_id.clone(),
                    project_id: temp_project_id.clone(),
                    title: "Temporary Session".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 150,
                    updated_at_ms: 250,
                    last_message_at_ms: Some(250),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
            ],
            session_groups: Vec::new(),
            organization: Some(vibex_core::RemoteSidebarOrganizationSnapshot {
                revision: 4,
                folders: vec![vibex_core::RemoteSidebarFolder {
                    id: "folder_remote_b".to_string(),
                    name: "Mirrored Folder".to_string(),
                    project_id: Some(project_id.as_str().to_string()),
                    workspace_id: None,
                    auto_archive_after_days: None,
                }],
                collapsed_project_ids: vec![project_id.as_str().to_string()],
                project_appearances: mirrored_project_appearances,
                unread_session_ids: vec![session_id.as_str().to_string()],
                ..Default::default()
            }),
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // Simulate clicking a session on non-focal runtime "remote-b":
        // focal authority switches, live sessions/workspaces clear, and `sessions_loaded`
        // stays `false` until `load_agent_overview` finishes.
        this.runtime_registry.set_active("remote-b");
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-b", cx);
        assert!(!this.sessions_loaded);
        assert!(this.workspaces.is_empty());
        assert!(this.sessions.is_empty());

        // Frame 1 in `render_agent_sidebar` calls `sidebar_filtered_groups()` first.
        // It must read from the mirror instead of caching an empty live projection that
        // would blank the sidebar and let GPUI clamp `sidebar_scroll` back to the top.
        let focal_groups = this.sidebar_filtered_groups();
        assert_eq!(
            focal_groups.len(),
            2,
            "focal sidebar_filtered_groups must fall back to mirror while sessions_loaded is false"
        );
        assert!(
            focal_groups
                .iter()
                .flat_map(|group| &group.compact_sessions)
                .any(|session| session.id == session_id)
        );

        let runtime_groups = this.sidebar_filtered_groups_for_runtime("remote-b");
        assert_eq!(
            runtime_groups.len(),
            2,
            "subsequent sidebar_filtered_groups_for_runtime must not observe a poisoned empty cache"
        );

        // Project header icons must not flash while `self.workspaces` is empty:
        // - Temporary session project keeps its green Sparkles default icon instead of
        //   falling back to `SidebarProjectAppearance::default()` (folder icon).
        // - Projects with mirrored custom logos keep their custom appearance on first switch.
        assert_eq!(
            this.sidebar_project_appearance_for_runtime("remote-b", temp_project_id.as_str()),
            expected_temp_appearance,
            "temporary session project icon must not flash to the generic folder icon during focal switch"
        );
        assert_eq!(
            this.sidebar_project_appearance(temp_project_id.as_str()),
            expected_temp_appearance,
            "direct sidebar_project_appearance must also fall back to the mirrored temporary project default"
        );
        assert_eq!(
            this.sidebar_project_appearance_for_runtime("remote-b", project_id.as_str())
                .logo,
            SidebarProjectLogo::Rocket,
            "mirrored custom project appearance must hold during first-time focal switch"
        );

        // First-time focal switch must also preserve the mirrored organization view
        // (folders, collapsed projects, unread markers) while live overview is loading.
        let org_view = this.sidebar_organization_view_for_runtime("remote-b");
        assert!(
            org_view
                .collapsed_project_ids
                .contains(project_id.as_str()),
            "mirrored collapsed project state must hold until live overview arrives"
        );
        assert_eq!(
            org_view
                .organization
                .folder("folder_remote_b")
                .map(|folder| folder.name.as_str()),
            Some("Mirrored Folder")
        );
        assert!(
            org_view.unread_session_ids.contains(session_id.as_str()),
            "mirrored unread marker must hold while live overview is loading"
        );

        // When no mirror exists and sessions are not yet loaded, calling
        // `sidebar_workspace_groups` must not poison `sidebar_store` with an empty entry.
        this.runtime_registry.set_active("remote-no-mirror");
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-no-mirror", cx);
        let empty_groups = this.sidebar_workspace_groups("");
        assert!(empty_groups.is_empty());
        assert!(
            this.sidebar_store
                .cached_projection("remote-no-mirror")
                .is_none(),
            "unloaded focal runtime without mirror must not cache an empty projection"
        );
    });
}

#[gpui::test]
fn selecting_session_does_not_show_sidebar_loading_row_for_delegated_probe(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let session_id = "session_plain_project_row";
        let parent_key = Some(session_id.to_string());

        // Simulate clicking a project session whose delegated tree node has not been fetched yet:
        // probing in the background must keep `loading == false` so the sidebar never flashes
        // a transient "Loading sessions" row underneath the clicked session.
        this.reveal_delegated_session(session_id, cx);
        assert_eq!(
            this.delegated_reveal_target.as_deref(),
            Some(session_id)
        );
        let page = this.delegated_pages.entry(parent_key.clone()).or_default();
        page.in_flight = true;
        assert!(
            !page.loading,
            "reveal_delegated_session must not set page.loading in the left sidebar"
        );
        assert!(
            this.render_delegated_page_action(session_id, cx).is_none(),
            "clicking a project session must not render a loading action row in the sidebar"
        );

        // A background probe failure for a session not known to have delegated children
        // must also stay silent instead of injecting a retry row under the clicked session.
        assert!(
            !this.record_delegated_page_failure(
                &parent_key,
                DelegatedPageLoad::Background,
                "transient rpc error".to_string(),
            ),
            "background probe failure on a session without known children must not create a sidebar error row"
        );
        assert!(this.render_delegated_page_action(session_id, cx).is_none());

        // Explicit interactive loads (e.g., clicking a disclosure chevron or Load more)
        // still surface retry errors when they fail.
        assert!(this.record_delegated_page_failure(
            &parent_key,
            DelegatedPageLoad::Interactive,
            "explicit load error".to_string(),
        ));
        assert!(this.render_delegated_page_action(session_id, cx).is_some());
    });

    // Guard against regressing `reveal_delegated_session` back to `Interactive` loads.
    let source = crate::app::app_source();
    let reveal_fn = source
        .split_once("    fn reveal_delegated_session(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Toggles one ownership-tree branch"))
        .map(|(body, _)| body)
        .expect("reveal_delegated_session should remain inspectable");
    assert!(!reveal_fn.contains("DelegatedPageLoad::Interactive"));
    assert!(reveal_fn.contains("DelegatedPageLoad::Background"));
}

#[gpui::test]
fn remote_sidebar_snapshot_hydrates_unread_and_parks_unread_per_authority(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let local_project = ProjectId::parse("project_local_unread").unwrap();
        let local_workspace = vibex_core::WorkspaceId::parse("workspace_local_unread").unwrap();
        let local_session_a = VibexSessionId::parse("session_local_a").unwrap();
        let local_session_b = VibexSessionId::parse("session_local_b").unwrap();

        let remote_project = ProjectId::parse("project_remote_unread").unwrap();
        let remote_workspace =
            vibex_core::WorkspaceId::parse("workspace_remote_unread").unwrap();
        let remote_session_a = VibexSessionId::parse("session_remote_a").unwrap();
        let remote_session_b = VibexSessionId::parse("session_remote_b").unwrap();

        // Seed local focal unread state.
        this.sessions_loaded = true;
        this.unread_agent_completion_session_ids
            .insert(local_session_a.as_str().to_string());
        this.unread_agent_message_counts
            .insert(local_session_a.as_str().to_string(), 2);

        // Seed a remote mirror with 2 unread sessions.
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-dev".to_string(),
            display_name: "dev".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: remote_project.clone(),
                name: "Remote".to_string(),
                root_path: "/srv/remote".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: remote_workspace.clone(),
                project_id: remote_project.clone(),
                root_path: "/srv/remote".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![
                SidebarSessionMirror {
                    id: remote_session_a.clone(),
                    workspace_id: remote_workspace.clone(),
                    project_id: remote_project.clone(),
                    title: "Remote A".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 100,
                    updated_at_ms: 200,
                    last_message_at_ms: Some(200),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
                SidebarSessionMirror {
                    id: remote_session_b.clone(),
                    workspace_id: remote_workspace.clone(),
                    project_id: remote_project.clone(),
                    title: "Remote B".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 150,
                    updated_at_ms: 250,
                    last_message_at_ms: Some(250),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
            ],
            session_groups: Vec::new(),
            organization: Some(vibex_core::RemoteSidebarOrganizationSnapshot {
                revision: 4,
                unread_session_ids: vec![
                    remote_session_a.as_str().to_string(),
                    remote_session_b.as_str().to_string(),
                ],
                ..Default::default()
            }),
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // Switch focal authority to remote-dev while targeting remote_session_a.
        this.runtime_registry.set_active("remote-dev");
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-dev", cx);
        this.pending_scoped_session_focus = Some(("remote-dev".to_string(), remote_session_a.clone()));
        assert!(!this.sessions_loaded);
        assert_eq!(
            this.projects_unread_count(),
            1,
            "while remote overview is loading, projects_unread_count must use the active mirror unread set excluding the pending clicked session"
        );

        // Hydrate remote organization snapshot while remote_session_a is selected.
        this.selected_session_id = Some(remote_session_a.clone());
        this.pending_scoped_session_focus = None;
        this.apply_remote_sidebar_organization_snapshot(
            &vibex_core::RemoteSidebarOrganizationSnapshot {
                revision: 5,
                unread_session_ids: vec![
                    remote_session_a.as_str().to_string(),
                    remote_session_b.as_str().to_string(),
                ],
                ..Default::default()
            },
        );
        assert!(
            !this
                .unread_agent_completion_session_ids
                .contains(remote_session_a.as_str()),
            "actively viewed remote session must be excluded from focal unread state"
        );
        assert!(
            this.unread_agent_completion_session_ids
                .contains(remote_session_b.as_str()),
            "clicking one remote session must not mark other unread remote sessions read"
        );

        // While remote is focal, local's parked organization view must keep local's own unread
        // state rather than leaking remote_session_b.
        let local_view = this.sidebar_organization_view_for(SidebarUiState::LOCAL_AUTHORITY);
        assert!(
            local_view
                .unread_session_ids
                .contains(local_session_a.as_str()),
            "parked local authority must retain its parked unread sessions"
        );
        assert!(
            !local_view
                .unread_session_ids
                .contains(remote_session_b.as_str()),
            "parked local authority must not leak focal remote unread sessions"
        );

        // Remote SetSessionsUnread mutations against the parked local authority must update
        // local's parked unread state cleanly without leaking into the focal remote state.
        let local_mirror = RuntimeSidebarMirror {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            display_name: "Local".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![SidebarProjectMirror {
                id: local_project.clone(),
                name: "Local".to_string(),
                root_path: "/local".to_string(),
            }],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: local_workspace.clone(),
                project_id: local_project.clone(),
                root_path: "/local".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![
                SidebarSessionMirror {
                    id: local_session_a.clone(),
                    workspace_id: local_workspace.clone(),
                    project_id: local_project.clone(),
                    title: "Local A".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 100,
                    updated_at_ms: 200,
                    last_message_at_ms: Some(200),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
                SidebarSessionMirror {
                    id: local_session_b.clone(),
                    workspace_id: local_workspace.clone(),
                    project_id: local_project.clone(),
                    title: "Local B".to_string(),
                    agent_id: "codex".to_string(),
                    state: "idle".to_string(),
                    created_at_ms: 150,
                    updated_at_ms: 250,
                    last_message_at_ms: Some(250),
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    needs_attention: false,
                    is_running: false,
                },
            ],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        };
        this.sidebar_mirrors.upsert(local_mirror);
        let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
        this.serve_sidebar_organization(
            SidebarOrganizationRequest::Mutate {
                mutation: Box::new(
                    vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread {
                        session_ids: vec![local_session_a.as_str().to_string()],
                        unread: false,
                    },
                ),
                expected_revision: None,
                reply: reply_tx,
            },
            cx,
        );
        let updated_local = reply_rx
            .try_recv()
            .expect("SetSessionsUnread reply should be sent synchronously")
            .expect("parked local SetSessionsUnread should succeed");
        assert!(
            !updated_local
                .unread_session_ids
                .contains(&local_session_a.as_str().to_string()),
            "clearing a parked local session unread flag must persist in parked state"
        );
        assert!(
            this.unread_agent_completion_session_ids
                .contains(remote_session_b.as_str()),
            "parked local unread mutation must not affect focal remote unread state"
        );

        // Switch back to local and verify parked unread state is restored (local_session_a
        // remains read after the parked mutation, and remote_session_b stays parked on remote).
        this.runtime_registry.set_active(LOCAL_RUNTIME_ID);
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        assert!(
            !this
                .unread_agent_completion_session_ids
                .contains(local_session_a.as_str())
        );
        assert!(
            !this
                .unread_agent_completion_session_ids
                .contains(remote_session_b.as_str())
        );
        let remote_view = this.sidebar_organization_view_for("server:remote-dev");
        assert!(
            remote_view
                .unread_session_ids
                .contains(remote_session_b.as_str()),
            "remote unread state must remain parked after switching back to local"
        );
    });
}

#[gpui::test]
fn snapshot_focal_sidebar_mirror_captures_bot_managed_sessions_and_renders_mirrored_badge(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let project_id = ProjectId::parse("project_bot_mirror").unwrap();
        let workspace_id = vibex_core::WorkspaceId::parse("workspace_bot_mirror").unwrap();
        let managed_session_id = VibexSessionId::parse("session_bot_managed").unwrap();
        let plain_session_id = VibexSessionId::parse("session_plain_unmanaged").unwrap();
        let bot_id = vibex_core::BotId::parse("bot_custodian").unwrap();

        let project = ProjectRecord {
            id: project_id.clone(),
            name: "Vibex".to_string(),
            root_path: "/workspace/vibex".to_string(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let workspace = WorkspaceRecord {
            id: workspace_id.clone(),
            project_id: project_id.clone(),
            root_path: "/workspace/vibex".to_string(),
            mode: WorkspaceMode::CurrentCheckout,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let make_session = |id: &VibexSessionId, title: &str| AgentSession {
            id: id.clone(),
            title: title.into(),
            project_id: project_id.clone(),
            workspace_id: workspace_id.clone(),
            workspace_root: "/workspace/vibex".into(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 250,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        this.workspaces = vec![(project, workspace)];
        this.sessions = vec![
            make_session(&managed_session_id, "Bot Managed"),
            make_session(&plain_session_id, "Plain Session"),
        ];
        this.bot_shell.statuses = vec![vibex_core::BotStatusSnapshot {
            bot: vibex_core::BotRecord {
                id: bot_id.clone(),
                slug: "custodian".to_string(),
                name: "Custodian".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
                template_id: None,
                avatar: vibex_core::BotAvatar::default(),
                reply_style: vibex_core::BotReplyStyle::default(),
                soul: String::new(),
                soul_sha256: String::new(),
                paused: false,
                first_look_completed: true,
                default_runtime: None,
                autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: Default::default(),
                execution_policy: Default::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: vibex_core::WorkspaceId::new(),
                home_session_id: None,
                accepted_offers: Vec::new(),
                memory_config: Default::default(),
                look_around: Default::default(),
                peer_link_preset: Default::default(),
                created_at_ms: 100,
                updated_at_ms: 200,
                archived_at_ms: None,
            },
            expression: vibex_core::BotExpressionState::Idle,
            active_workers: Vec::new(),
            managed_sessions: vec![vibex_core::BotManagedSessionSummary {
                bot_id: bot_id.clone(),
                bot_name: "Custodian".to_string(),
                bot_avatar: vibex_core::BotAvatar::default(),
                session_id: managed_session_id.clone(),
                project_id: project_id.clone(),
                project_name: "Vibex".to_string(),
                workspace_id: workspace_id.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                branch_name: Some("main".to_string()),
                title: "Bot Managed".to_string(),
                session_state: AgentSessionState::Idle,
                origin: vibex_core::BotManagedSessionOrigin::Created,
                custody_state: vibex_core::BotManagedSessionState::Controlled,
                keep_open: false,
                needs_attention: false,
                item_id: None,
                item_number: None,
                created_at_ms: 100,
                updated_at_ms: 200,
            }],
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: String::new(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
        }];

        let mut mirror = this.snapshot_focal_sidebar_mirror();
        assert_eq!(
            mirror
                .bot_managed_sessions
                .get(&managed_session_id)
                .map(|entry| entry.bot_name.as_str()),
            Some("Custodian"),
            "snapshot_focal_sidebar_mirror must preserve Bot custody metadata"
        );
        assert!(
            !mirror.bot_managed_sessions.contains_key(&plain_session_id),
            "unmanaged sessions must not get Bot custody metadata"
        );

        // Store the snapshot under a non-focal remote runtime and verify mirrored badge renders.
        mirror.runtime_id = "remote-dev".to_string();
        this.sidebar_mirrors.upsert(mirror);
        let remote_rt = this.sidebar_runtime_render_context("remote-dev", false, true);
        assert!(
            this.render_mirrored_sidebar_bot_session_badge(&remote_rt, &managed_session_id, cx)
                .is_some(),
            "non-focal remote Bot-managed session must render its mirrored Bot custody badge"
        );
        assert!(
            this.render_mirrored_sidebar_bot_session_badge(&remote_rt, &plain_session_id, cx)
                .is_none(),
            "non-focal unmanaged session must not render a Bot custody badge"
        );

        this.ui_state.bot_sidebar.enabled = false;
        assert!(
            this.render_mirrored_sidebar_bot_session_badge(&remote_rt, &managed_session_id, cx)
                .is_none(),
            "mirrored Bot custody badge must respect the bot_sidebar.enabled flag"
        );
    });
}

#[gpui::test]
fn remote_sidebar_user_and_bot_session_filters_use_mirrored_bot_metadata_across_instances(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let remote_project_id = ProjectId::parse("project_remote_filter").unwrap();
        let remote_workspace_id =
            vibex_core::WorkspaceId::parse("workspace_remote_filter").unwrap();
        let bot_active_id = VibexSessionId::parse("session_remote_bot_active").unwrap();
        let bot_paused_id = VibexSessionId::parse("session_remote_bot_paused").unwrap();
        let bot_released_id = VibexSessionId::parse("session_remote_bot_released").unwrap();
        let user_handed_id = VibexSessionId::parse("session_remote_user_handed").unwrap();
        let plain_user_id = VibexSessionId::parse("session_remote_plain_user").unwrap();
        let bot_id = vibex_core::BotId::parse("bot_remote_filter").unwrap();

        let make_mirror_session = |id: &VibexSessionId, title: &str, updated_at_ms: i64| {
            SidebarSessionMirror {
                id: id.clone(),
                workspace_id: remote_workspace_id.clone(),
                project_id: remote_project_id.clone(),
                title: title.to_string(),
                agent_id: "codex".to_string(),
                state: "idle".to_string(),
                created_at_ms: updated_at_ms - 50,
                updated_at_ms,
                last_message_at_ms: Some(updated_at_ms),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention: false,
                is_running: false,
            }
        };

        let mut bot_managed_sessions = BTreeMap::new();
        bot_managed_sessions.insert(
            bot_active_id.clone(),
            crate::sidebar_mirror::SidebarBotManagedSessionMirror {
                bot_id: bot_id.clone(),
                bot_name: "RemoteBot".to_string(),
                bot_avatar: vibex_core::BotAvatar::default(),
                origin: vibex_core::BotManagedSessionOrigin::Created,
                custody_state: vibex_core::BotManagedSessionState::Controlled,
            },
        );
        bot_managed_sessions.insert(
            bot_paused_id.clone(),
            crate::sidebar_mirror::SidebarBotManagedSessionMirror {
                bot_id: bot_id.clone(),
                bot_name: "RemoteBot".to_string(),
                bot_avatar: vibex_core::BotAvatar::default(),
                origin: vibex_core::BotManagedSessionOrigin::Created,
                custody_state: vibex_core::BotManagedSessionState::PausedByHuman,
            },
        );
        bot_managed_sessions.insert(
            user_handed_id.clone(),
            crate::sidebar_mirror::SidebarBotManagedSessionMirror {
                bot_id: bot_id.clone(),
                bot_name: "RemoteBot".to_string(),
                bot_avatar: vibex_core::BotAvatar::default(),
                origin: vibex_core::BotManagedSessionOrigin::HandedOver,
                custody_state: vibex_core::BotManagedSessionState::Controlled,
            },
        );
        let bot_created_session_ids = BTreeSet::from([
            bot_active_id.clone(),
            bot_paused_id.clone(),
            bot_released_id.clone(),
        ]);

        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-gpu".to_string(),
            display_name: "Remote GPU".to_string(),
            is_live: true,
            synced_at_ms: Some(2_000),
            projects: vec![SidebarProjectMirror {
                id: remote_project_id.clone(),
                name: "Remote Repo".to_string(),
                root_path: "/srv/remote-repo".to_string(),
            }],
            workspaces: vec![SidebarWorkspaceMirror {
                id: remote_workspace_id.clone(),
                project_id: remote_project_id.clone(),
                root_path: "/srv/remote-repo".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![
                make_mirror_session(&bot_active_id, "Bot Active", 500),
                make_mirror_session(&bot_paused_id, "Bot Paused", 490),
                make_mirror_session(&bot_released_id, "Bot Released", 480),
                make_mirror_session(&user_handed_id, "User Handed", 470),
                make_mirror_session(&plain_user_id, "Plain User", 460),
            ],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions,
            bot_created_session_ids,
        });

        // Populate local focal `bot_shell.statuses` so switching to the remote
        // instance exercises the real-world case where previous-backend
        // `statuses` are non-empty during `reset_for_backend_switch()`.
        let local_bot_id = vibex_core::BotId::parse("bot_local_prev").unwrap();
        this.bot_shell.statuses = vec![vibex_core::BotStatusSnapshot {
            bot: vibex_core::BotRecord {
                id: local_bot_id,
                slug: "local-bot".to_string(),
                name: "LocalBot".to_string(),
                description: String::new(),
                backing_kind: Default::default(),
                cloud_assistant_account_id: None,
                template_id: None,
                avatar: vibex_core::BotAvatar::default(),
                reply_style: vibex_core::BotReplyStyle::default(),
                soul: String::new(),
                soul_sha256: String::new(),
                paused: false,
                first_look_completed: true,
                default_runtime: None,
                autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: Default::default(),
                execution_policy: Default::default(),
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: vibex_core::WorkspaceId::new(),
                home_session_id: None,
                accepted_offers: Vec::new(),
                memory_config: Default::default(),
                look_around: Default::default(),
                peer_link_preset: Default::default(),
                created_at_ms: 100,
                updated_at_ms: 200,
                archived_at_ms: None,
            },
            expression: vibex_core::BotExpressionState::Idle,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: String::new(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
        }];

        let collect_ids = |groups: &Rc<Vec<SidebarProjectProjection>>| -> BTreeSet<String> {
            groups
                .iter()
                .flat_map(|g| &g.compact_sessions)
                .map(|s| s.id.as_str().to_string())
                .collect()
        };

        let mut bot_filter = SidebarSessionFilters::default();
        bot_filter.toggle(SidebarSessionFilter::BotSessions, true);
        let mut user_filter = SidebarSessionFilters::default();
        user_filter.toggle(SidebarSessionFilter::UserSessions, true);

        let expected_bot_ids = BTreeSet::from([
            bot_active_id.as_str().to_string(),
            bot_paused_id.as_str().to_string(),
            bot_released_id.as_str().to_string(),
            user_handed_id.as_str().to_string(),
        ]);
        let expected_user_ids = BTreeSet::from([
            bot_paused_id.as_str().to_string(),
            bot_released_id.as_str().to_string(),
            plain_user_id.as_str().to_string(),
        ]);

        // 1. Non-focal remote instance (e.g. clicking its tab in multi-instance sidebar):
        // Bot sessions filter must show remote Bot sessions and User sessions filter
        // must exclude sessions currently under active Bot write control.
        this.set_sidebar_session_filter(bot_filter, cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups_for_runtime("remote-gpu")),
            expected_bot_ids,
            "non-focal remote Bot sessions filter must classify via mirrored Bot metadata"
        );
        this.set_sidebar_session_filter(user_filter, cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups_for_runtime("remote-gpu")),
            expected_user_ids,
            "non-focal remote User sessions filter must exclude Bot-controlled sessions"
        );

        // 2. Switching focal authority to the remote instance while `!sessions_loaded`
        // and `bot_shell` has been reset for the backend switch:
        this.runtime_registry.set_active("remote-gpu");
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-gpu", cx);
        assert!(!this.sessions_loaded);
        assert!(this.bot_shell.is_awaiting_backend_snapshot());

        this.set_sidebar_session_filter(bot_filter, cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups()),
            expected_bot_ids,
            "focal remote Bot sessions filter must fall back to mirror while sessions load"
        );
        this.set_sidebar_session_filter(user_filter, cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups()),
            expected_user_ids,
            "focal remote User sessions filter must fall back to mirror while sessions load"
        );

        // 3. Once `sessions_loaded` becomes true, before the incoming backend's
        // `apply_bots_snapshot` lands, filtering and focal mirror snapshotting
        // must still use the incoming runtime's mirrored Bot metadata even though
        // previous-runtime `bot_shell.statuses` is non-empty.
        let (remote_workspaces, remote_sessions, _) = this
            .sidebar_mirrors
            .get("remote-gpu")
            .expect("remote mirror")
            .to_projection_inputs();
        this.workspaces = remote_workspaces;
        this.sessions = remote_sessions;
        this.sessions_loaded = true;
        this.invalidate_sidebar_projection_cache();

        this.set_sidebar_session_filter(bot_filter, cx);
        let focal_bot_groups = this.sidebar_filtered_groups();
        assert_eq!(
            collect_ids(&focal_bot_groups),
            expected_bot_ids,
            "focal remote Bot sessions filter must fall back to mirror while Bot snapshot is pending"
        );
        assert_eq!(
            focal_bot_groups
                .iter()
                .flat_map(|g| &g.workspaces)
                .map(|ws| ws.agent_summary.total)
                .sum::<usize>(),
            expected_bot_ids.len(),
            "filtered focal project badge count must reflect Bot sessions filter"
        );
        this.set_sidebar_session_filter(user_filter, cx);
        let focal_user_groups = this.sidebar_filtered_groups();
        assert_eq!(
            collect_ids(&focal_user_groups),
            expected_user_ids,
            "focal remote User sessions filter must fall back to mirror while Bot snapshot is pending"
        );
        assert_eq!(
            focal_user_groups
                .iter()
                .flat_map(|g| &g.workspaces)
                .map(|ws| ws.agent_summary.total)
                .sum::<usize>(),
            expected_user_ids.len(),
            "filtered focal project badge count must reflect User sessions filter"
        );

        let preserved_mirror = this.snapshot_focal_sidebar_mirror();
        assert!(preserved_mirror.bot_managed_sessions.contains_key(&bot_active_id));
        assert!(preserved_mirror.bot_created_session_ids.contains(&bot_released_id));
    });
}

#[gpui::test]
fn remote_sidebar_posture_today_unread_failed_waiting_and_pinned_filters(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let now_ms = unix_timestamp_ms();
        let yesterday_ms = now_ms - 48 * 60 * 60 * 1000;
        let remote_project = ProjectId::parse("project_remote_all_filters").unwrap();
        let remote_workspace =
            vibex_core::WorkspaceId::parse("workspace_remote_all_filters").unwrap();

        let s_running = VibexSessionId::parse("session_remote_running").unwrap();
        let s_waiting = VibexSessionId::parse("session_remote_waiting").unwrap();
        let s_failed = VibexSessionId::parse("session_remote_failed").unwrap();
        let s_unread = VibexSessionId::parse("session_remote_unread").unwrap();
        let s_pinned = VibexSessionId::parse("session_remote_pinned").unwrap();
        let s_old_idle = VibexSessionId::parse("session_remote_old_idle").unwrap();

        let make_session = |id: &VibexSessionId,
                            title: &str,
                            state: &str,
                            is_running: bool,
                            needs_attention: bool,
                            ts_ms: i64| SidebarSessionMirror {
            id: id.clone(),
            workspace_id: remote_workspace.clone(),
            project_id: remote_project.clone(),
            title: title.to_string(),
            agent_id: "codex".to_string(),
            state: state.to_string(),
            created_at_ms: ts_ms - 100,
            updated_at_ms: ts_ms,
            last_message_at_ms: Some(ts_ms),
            archived_at_ms: None,
            deleted_at_ms: None,
            needs_attention,
            is_running,
        };

        let remote_mirror = RuntimeSidebarMirror {
            runtime_id: "remote-filters".to_string(),
            display_name: "Remote Filters".to_string(),
            is_live: true,
            synced_at_ms: Some(now_ms),
            projects: vec![SidebarProjectMirror {
                id: remote_project.clone(),
                name: "Remote Filters Repo".to_string(),
                root_path: "/srv/remote-filters".to_string(),
            }],
            workspaces: vec![SidebarWorkspaceMirror {
                id: remote_workspace.clone(),
                project_id: remote_project.clone(),
                root_path: "/srv/remote-filters".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![
                make_session(&s_running, "Running", "running", true, false, now_ms),
                // Running + needs_attention must resolve to NeedsInput (Waiting for you),
                // matching focal `sidebar_session_row_state`.
                make_session(&s_waiting, "Waiting", "running", true, true, now_ms),
                make_session(&s_failed, "Failed", "error", false, true, yesterday_ms),
                make_session(&s_unread, "Unread", "idle", false, false, now_ms),
                make_session(&s_pinned, "Pinned", "idle", false, false, yesterday_ms),
                make_session(&s_old_idle, "Old Idle", "idle", false, false, yesterday_ms),
            ],
            session_groups: Vec::new(),
            organization: Some(vibex_core::RemoteSidebarOrganizationSnapshot {
                revision: 2,
                pinned_session_ids: vec![s_pinned.as_str().to_string()],
                unread_session_ids: vec![
                    s_unread.as_str().to_string(),
                    // Running suppresses unread on both focal and remote rows.
                    s_running.as_str().to_string(),
                ],
                ..Default::default()
            }),
            attention_session_ids: BTreeSet::from([s_waiting.clone(), s_failed.clone()]),
            running_session_count: 2,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        };
        this.sidebar_mirrors.upsert(remote_mirror.clone());

        let collect_ids = |groups: &Rc<Vec<SidebarProjectProjection>>| -> BTreeSet<String> {
            groups
                .iter()
                .flat_map(|g| &g.compact_sessions)
                .map(|s| s.id.as_str().to_string())
                .collect()
        };
        let filter_of = |f: SidebarSessionFilter| {
            let mut set = SidebarSessionFilters::default();
            set.toggle(f, true);
            set
        };

        let project_counts = |groups: &Rc<Vec<SidebarProjectProjection>>| -> (usize, usize) {
            let total = groups
                .iter()
                .flat_map(|g| &g.workspaces)
                .map(|ws| ws.agent_summary.total)
                .sum::<usize>();
            let running = groups
                .iter()
                .flat_map(|g| &g.workspaces)
                .map(|ws| ws.agent_summary.running)
                .sum::<usize>();
            (total, running)
        };

        // Running
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Running), cx);
        let running_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(
            collect_ids(&running_groups),
            BTreeSet::from([s_running.as_str().to_string()])
        );
        assert_eq!(project_counts(&running_groups), (1, 1));

        // Waiting for you (outranks running when both flags are set)
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::WaitingForYou), cx);
        let waiting_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(
            collect_ids(&waiting_groups),
            BTreeSet::from([s_waiting.as_str().to_string()])
        );
        assert_eq!(project_counts(&waiting_groups), (1, 0));

        // Failed
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Failed), cx);
        let failed_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(
            collect_ids(&failed_groups),
            BTreeSet::from([s_failed.as_str().to_string()])
        );
        assert_eq!(project_counts(&failed_groups), (1, 0));

        // Unread (excludes Running)
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Unread), cx);
        let unread_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(
            collect_ids(&unread_groups),
            BTreeSet::from([s_unread.as_str().to_string()])
        );
        assert_eq!(project_counts(&unread_groups), (1, 0));

        // Pinned
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Pinned), cx);
        let pinned_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(
            collect_ids(&pinned_groups),
            BTreeSet::from([s_pinned.as_str().to_string()])
        );
        assert_eq!(project_counts(&pinned_groups), (1, 0));

        // Today
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Today), cx);
        let today_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(
            collect_ids(&today_groups),
            BTreeSet::from([
                s_running.as_str().to_string(),
                s_waiting.as_str().to_string(),
                s_unread.as_str().to_string(),
            ])
        );
        assert_eq!(project_counts(&today_groups), (3, 1));

        // Clearing the filter restores the full project counts.
        this.set_sidebar_session_filter(SidebarSessionFilters::default(), cx);
        let all_groups = this.sidebar_filtered_groups_for_runtime("remote-filters");
        assert_eq!(project_counts(&all_groups), (6, 1));

        // Offline cached mirror still preserves Failed and Pinned filters.
        this.sidebar_mirrors
            .upsert(remote_mirror.strip_transient_for_cache());
        this.sidebar_store.invalidate_projection("remote-filters");
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Failed), cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups_for_runtime("remote-filters")),
            BTreeSet::from([s_failed.as_str().to_string()])
        );
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Pinned), cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups_for_runtime("remote-filters")),
            BTreeSet::from([s_pinned.as_str().to_string()])
        );

        // Parked local background unread completions remain visible under Unread
        // when a remote instance is focal.
        let local_project = ProjectId::parse("project_local_parked_unread").unwrap();
        let local_workspace =
            vibex_core::WorkspaceId::parse("workspace_local_parked_unread").unwrap();
        let local_s1 = VibexSessionId::parse("session_local_bg_done").unwrap();
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: LOCAL_RUNTIME_ID.to_string(),
            display_name: "Local".to_string(),
            is_live: true,
            synced_at_ms: Some(now_ms),
            projects: vec![SidebarProjectMirror {
                id: local_project.clone(),
                name: "Local Repo".to_string(),
                root_path: "/local/repo".to_string(),
            }],
            workspaces: vec![SidebarWorkspaceMirror {
                id: local_workspace.clone(),
                project_id: local_project.clone(),
                root_path: "/local/repo".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: vec![SidebarSessionMirror {
                id: local_s1.clone(),
                workspace_id: local_workspace.clone(),
                project_id: local_project.clone(),
                title: "Local Done".to_string(),
                agent_id: "codex".to_string(),
                state: "idle".to_string(),
                created_at_ms: now_ms - 100,
                updated_at_ms: now_ms,
                last_message_at_ms: Some(now_ms),
                archived_at_ms: None,
                deleted_at_ms: None,
                needs_attention: false,
                is_running: false,
            }],
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });
        this.runtime_registry.set_active("remote-filters");
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-filters", cx);

        assert!(this.apply_parked_local_unread_completion(local_s1.as_str().to_string(), 10));
        this.set_sidebar_session_filter(filter_of(SidebarSessionFilter::Unread), cx);
        assert_eq!(
            collect_ids(&this.sidebar_filtered_groups_for_runtime(LOCAL_RUNTIME_ID)),
            BTreeSet::from([local_s1.as_str().to_string()])
        );

        // Clearing parked local unread (e.g. session resumed running) hides it again.
        assert!(this.clear_parked_local_unread(&[local_s1.as_str().to_string()], false));
        assert!(
            collect_ids(&this.sidebar_filtered_groups_for_runtime(LOCAL_RUNTIME_ID)).is_empty()
        );
    });
}

#[gpui::test]
fn authority_new_session_cache_preserves_agents_and_workspace_across_runtime_switches(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        let local_project = ProjectId::parse("project_local_cached").unwrap();
        let local_workspace = vibex_core::WorkspaceId::parse("workspace_local_cached").unwrap();
        let remote_project_a = ProjectId::parse("project_remote_mirror_a").unwrap();
        let remote_project_b = ProjectId::parse("project_remote_mirror_b").unwrap();
        let remote_workspace_a =
            vibex_core::WorkspaceId::parse("workspace_remote_mirror_a").unwrap();
        let agent_entry: vibex_core::AgentSnapshotEntry =
            serde_json::from_value(serde_json::json!({
                "id": "codex",
                "label": "Codex",
                "runtimeKind": "acp",
                "sourceKind": "builtin",
                "added": true,
                "enabled": true,
                "orderIndex": 0,
                "installed": true,
                "configured": true,
                "installStatus": "installed",
                "managedInstall": {"managed": true, "status": "installed"},
                "configStatus": "configured",
                "runtimeStatus": "ready",
                "models": ["gpt-5.4"],
                "modes": [],
                "capabilityHints": [],
                "env": {},
                "params": {},
                "diagnostics": [],
                "nativeConfigPaths": []
            }))
            .expect("agent fixture");

        // Populate local new-session state with agents, selected agent, and project draft.
        this.sessions_loaded = true;
        this.agent_snapshots = vec![agent_entry.clone()];
        this.new_session_agent_id = Some(AgentId::parse("codex").unwrap());
        this.new_session_workspace.project_id = Some(local_project.clone());
        this.new_session_workspace.origin_workspace_id = Some(local_workspace.clone());
        this.new_session_workspace.submission.stage = NewSessionSubmissionStage::CreatingSession;
        this.new_session_workspace.submission.error_code = Some("stale_error".to_string());

        // Seed a mirror for an unvisited remote runtime.
        this.sidebar_mirrors.upsert(RuntimeSidebarMirror {
            runtime_id: "remote-a".to_string(),
            display_name: "Remote A".to_string(),
            is_live: true,
            synced_at_ms: Some(1_000),
            projects: vec![
                SidebarProjectMirror {
                    id: remote_project_a.clone(),
                    name: "Remote Repo A".to_string(),
                    root_path: "/srv/repo-a".to_string(),
                },
                SidebarProjectMirror {
                    id: remote_project_b.clone(),
                    name: "Remote Repo B".to_string(),
                    root_path: "/srv/repo-b".to_string(),
                },
            ],
            workspaces: vec![crate::sidebar_mirror::SidebarWorkspaceMirror {
                id: remote_workspace_a.clone(),
                project_id: remote_project_a.clone(),
                root_path: "/srv/repo-a".to_string(),
                branch: Some("main".to_string()),
                is_worktree: false,
            }],
            sessions: Vec::new(),
            session_groups: Vec::new(),
            organization: None,
            attention_session_ids: BTreeSet::new(),
            running_session_count: 0,
            bot_managed_sessions: BTreeMap::new(),
            bot_created_session_ids: BTreeSet::new(),
        });

        // Switch from local to unvisited remote-a: local gets cached, remote-a misses cache
        // and immediately seeds its workspace project from the mirror without flashing empty.
        this.reset_authority_state(cx);
        this.activate_sidebar_authority("server:remote-a", cx);
        this.new_session_workspace
            .clear(RequestId::new().to_string(), PathBuf::new());
        let restored_remote =
            this.restore_authority_new_session_state("server:remote-a", "remote-a");
        assert!(
            !restored_remote,
            "first switch to unvisited remote authority should report cache miss"
        );
        assert_eq!(
            this.new_session_workspace.project_id.as_ref(),
            Some(&remote_project_a),
            "cache miss must seed new_session_workspace.project_id from sidebar mirror"
        );

        // Switch back to local: cache hit restores agents, selected agent, and project draft
        // immediately while stripping transient submission state.
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        let restored_local = this
            .restore_authority_new_session_state(SidebarUiState::LOCAL_AUTHORITY, LOCAL_RUNTIME_ID);
        assert!(
            restored_local,
            "returning to previously loaded local authority must hit the new-session cache"
        );
        assert_eq!(this.agent_snapshots.len(), 1);
        assert_eq!(
            this.new_session_agent_id.as_ref().map(|id| id.as_str()),
            Some("codex")
        );
        assert_eq!(
            this.new_session_workspace.project_id.as_ref(),
            Some(&local_project)
        );
        assert_eq!(
            this.new_session_workspace.origin_workspace_id.as_ref(),
            Some(&local_workspace)
        );
        assert_eq!(
            this.new_session_workspace.submission.stage,
            NewSessionSubmissionStage::Idle
        );
        assert!(this.new_session_workspace.submission.error_code.is_none());
        assert!(!this.new_session_workspace_needs_inferred_target);

        // Explicit scoped new-session project overrides a cached project cleanly.
        this.pending_scoped_new_session_runtime = Some(LOCAL_RUNTIME_ID.to_string());
        this.pending_scoped_new_session_project = Some(remote_project_b.clone());
        assert!(this.restore_authority_new_session_state(
            SidebarUiState::LOCAL_AUTHORITY,
            LOCAL_RUNTIME_ID,
        ));
        assert_eq!(
            this.new_session_workspace.project_id.as_ref(),
            Some(&remote_project_b)
        );
        assert!(
            this.new_session_workspace.origin_workspace_id.is_none(),
            "explicit scoped project override must clear stale origin_workspace_id"
        );
    });
}

#[gpui::test]
fn switching_authorities_keeps_preferred_agent_and_agent_account_over_codex_and_provider(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let antigravity = AgentId::parse("antigravity").unwrap();
    let codex = AgentId::parse("codex").unwrap();
    let local_ctx = vibex_core::AgentAuthContextId::new();
    let dev_ctx = vibex_core::AgentAuthContextId::new();
    let magpie_profile = vibex_core::ProviderProfileId::parse("provider_magpie").unwrap();
    let local_neon = SessionRuntimeSelection {
        model: RuntimeModelSelection::explicit("gemini-4-neon"),
        reasoning_effort: Some("xhigh".into()),
        ..SessionRuntimeSelection::agent_default(antigravity.clone(), local_ctx.clone())
    };
    let make_agent = |id: &str, label: &str, order: u32| -> AgentSnapshotEntry {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "label": label,
            "runtimeKind": "acp",
            "sourceKind": "builtin",
            "added": true,
            "enabled": true,
            "orderIndex": order,
            "installed": true,
            "configured": true,
            "installStatus": "installed",
            "managedInstall": {"managed": true, "status": "installed"},
            "configStatus": "configured",
            "runtimeStatus": "ready",
            "models": [],
            "modes": [],
            "capabilityHints": [],
            "env": {},
            "params": {},
            "diagnostics": [],
            "nativeConfigPaths": []
        }))
        .expect("agent fixture")
    };
    let agents = vec![
        make_agent("codex", "Codex", 0),
        make_agent("antigravity", "Google Antigravity", 1),
    ];
    let magpie_option = SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(
            antigravity.clone(),
            magpie_profile,
            "models/anyrouter/gemini-4-neon",
        ),
        agent_label: "Google Antigravity".into(),
        auth_source_label: "Magpie".into(),
        model_label: "models/anyrouter/gemini-4-neon".into(),
        reasoning_efforts: Vec::new(),
        modes: Vec::new(),
        features: Vec::new(),
        availability: vibex_core::RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let dev_neon_option = SessionRuntimeOption {
        selection: SessionRuntimeSelection {
            model: RuntimeModelSelection::explicit("gemini-4-neon"),
            ..SessionRuntimeSelection::agent_default(antigravity.clone(), dev_ctx.clone())
        },
        agent_label: "Google Antigravity".into(),
        auth_source_label: "Agent Account".into(),
        model_label: "Gemini Neon".into(),
        reasoning_efforts: vec![vibex_core::SessionConfigValue {
            value: "xhigh".into(),
            label: Some("XHigh".into()),
        }],
        modes: Vec::new(),
        features: Vec::new(),
        availability: vibex_core::RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let provisional_dev_catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![magpie_option.clone()],
    };
    let enriched_dev_catalog = SessionRuntimeOptionCatalog {
        revision: 2,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![magpie_option, dev_neon_option],
    };

    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            // On local, the user works with Antigravity AgentAccount + Gemini Neon.
            this.remember_runtime_selection(&local_neon);
            this.new_session_draft_initialized = true;
            this.new_session_open = false;

            // Switch to unvisited remote authority `server:dev`.
            this.reset_authority_state(cx);
            this.activate_sidebar_authority("server:dev", cx);
            assert!(
                !this.new_session_draft_initialized,
                "switching authority while new-session is closed with an empty draft should allow re-initialization"
            );

            // Even if dev auto-selected an old Codex session, opening a new session
            // must follow the remembered Antigravity preference instead of Codex.
            let old_codex_session_id = VibexSessionId::parse("session_dev_old_codex").unwrap();
            this.sessions = vec![AgentSession {
                id: old_codex_session_id.clone(),
                title: "Old Codex".into(),
                project_id: ProjectId::parse("project_dev").unwrap(),
                workspace_id: vibex_core::WorkspaceId::parse("workspace_dev").unwrap(),
                workspace_root: "/srv/dev".into(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: codex.clone(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 1,
                updated_at_ms: 1,
                last_message_at_ms: 1,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: SessionToolSettings::default(),
                transport: vibex_core::SessionTransport::Acp,
                terminal: None,
            }];
            this.selected_session_id = Some(old_codex_session_id);
            this.agent_snapshots = agents.clone();

            // Frame 1: provisional profile-only catalog arrives (only Magpie, no AgentAccount).
            this.runtime_catalog = Some(Arc::new(provisional_dev_catalog));
            this.runtime_catalog_is_provisional = true;
            this.open_new_session(None, window, cx);
            assert_eq!(this.new_session_agent_id.as_ref(), Some(&antigravity));
            assert!(
                matches!(
                    this.new_session_runtime_selection
                        .as_ref()
                        .map(|selection| &selection.auth_source),
                    Some(RuntimeAuthSource::AgentAccount { .. })
                ),
                "provisional profile-only catalog must not flash Magpie ahead of AgentAccount"
            );
            assert!(this.new_session_runtime_selection_provisional);

            // Frame 2: authoritative catalog arrives with dev's AgentAccount + Gemini Neon.
            this.runtime_catalog = Some(Arc::new(enriched_dev_catalog));
            this.runtime_catalog_is_provisional = false;
            if this.new_session_runtime_selection_provisional {
                this.new_session_runtime_selection = None;
                this.new_session_runtime_selection_provisional = false;
            }
            this.reconcile_new_session_runtime_selection();
            let resolved = this
                .new_session_runtime_selection
                .as_ref()
                .expect("enriched dev catalog must resolve a selection");
            assert_eq!(resolved.agent_id, antigravity);
            assert_eq!(
                resolved.auth_source,
                RuntimeAuthSource::agent_account(dev_ctx.clone())
            );
            assert_eq!(resolved.model_id(), Some("gemini-4-neon"));
            assert_eq!(resolved.reasoning_effort.as_deref(), Some("xhigh"));

            // Persisting dev's selection and switching back to local keeps local's auth_context_id.
            this.remember_runtime_selection(&resolved.clone());
            this.reset_authority_state(cx);
            this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
            assert_eq!(
                this.ui_state.composer.default_runtime_selection,
                Some(local_neon)
            );
        });
    });
}

#[test]
fn side_chat_activity_and_selection_overlays_stay_isolated_from_root_workbench() {
    let app_source = crate::app::app_source();
    let activity_bar = app_source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n        let drop_target = cx"))
        .map(|(body, _)| body)
        .expect("render_right_rail_activity_bar should remain inspectable");
    assert!(
        !activity_bar.contains("code_workbench.read(cx)"),
        "render_right_rail_activity_bar must read the mirrored active side-chat set instead of code_workbench.read(cx)"
    );
    assert!(activity_bar.contains("code_active_side_chat_session_ids"));

    let side_chat_slot = app_source
        .split_once("RightRailActivity::SideChat => {")
        .and_then(|(_, tail)| tail.split_once("\n            let drop_position = drop_target"))
        .map(|(body, _)| body)
        .expect("RightRailActivity::SideChat branch should remain inspectable");
    assert!(
        side_chat_slot.contains("this.toggle_side_chat_for_selected(window, cx)"),
        "the right-rail side-chat button must toggle open/closed like the other activity buttons"
    );

    let cascade_scope = app_source
        .split_once("    fn composer_menu_scope_focused(&self) -> bool {")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("composer_menu_scope_focused should remain inspectable");
    assert!(
        cascade_scope.contains("composer_runtime_menu_session_id"),
        "runtime cascade popovers must scope to the active menu session so side chat can adjust its own runtime"
    );

    let pane_wrapper = app_source
        .split_once("    fn session_group_pane_with_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Gives every painted pane a complete view"))
        .map(|(body, _)| body)
        .expect("session_group_pane_with_composer should remain inspectable");
    assert!(
        pane_wrapper.contains("composer_fullscreen"),
        "expanding a side chat or split pane composer must collapse only that pane's conversation"
    );

    let features_source = include_str!("../../session_features.rs");
    assert!(
        features_source.contains("可以询问主聊天的内容，不打断当前的主聊天"),
        "side chat empty state must display its dedicated prompt copy"
    );

    let render_fn = app_source
        .split_once("impl Render for VibexWorkbench {")
        .and_then(|(_, tail)| tail.split_once("\nimpl VibexWorkbench {"))
        .map(|(body, _)| body)
        .expect("VibexWorkbench::render should remain inspectable");
    assert!(
        render_fn.contains("ensure_selection_translation_overlay_view(cx)"),
        "selection and translation overlays must mount behind a dedicated retained view"
    );
    assert!(
        !render_fn.contains("self.render_selection_floating_menu_overlay("),
        "VibexWorkbench::render must not invoke render_selection_floating_menu_overlay inline"
    );
    assert!(
        !render_fn.contains("self.render_translation_hover_overlay("),
        "VibexWorkbench::render must not invoke render_translation_hover_overlay inline"
    );

    let menu_overlay = features_source
        .split_once("    fn render_selection_floating_menu_overlay(")
        .and_then(|(_, tail)| tail.split_once("\n    fn find_markdown_surface_entry("))
        .map(|(body, _)| body)
        .expect("render_selection_floating_menu_overlay should remain inspectable");
    assert!(
        menu_overlay.contains("overlay_weak.update(cx, |_, cx| cx.notify())"),
        "selection menu animation frames must notify only SelectionTranslationOverlayView"
    );

    let hover_overlay = features_source
        .split_once("    fn render_translation_hover_overlay(")
        .map(|(_, tail)| tail)
        .expect("render_translation_hover_overlay should remain inspectable");
    assert!(
        hover_overlay.contains("overlay_weak.update(cx, |_, cx| cx.notify())"),
        "translation hover animation frames must notify only SelectionTranslationOverlayView"
    );
}

#[test]
fn sidebar_top_nav_drag_resolution_and_repo_hub_only_disable_contract() {
    let visible = [
        SidebarTopNavItem::NewSession,
        SidebarTopNavItem::ConfigCenter,
        SidebarTopNavItem::UsageStatistics,
        SidebarTopNavItem::RepoHub,
    ];

    // Dropping an item onto itself is always ignored.
    assert_eq!(
        resolve_top_nav_drop_target(
            &visible,
            SidebarTopNavItem::NewSession,
            SidebarTopNavItem::NewSession,
            false,
            true,
        ),
        None
    );

    // Dragging item 0 onto top half of adjacent item 1 flips to `after = true`
    // so dragging downward always produces immediate visual feedback.
    assert_eq!(
        resolve_top_nav_drop_target(
            &visible,
            SidebarTopNavItem::NewSession,
            SidebarTopNavItem::ConfigCenter,
            false,
            true,
        ),
        Some(SidebarTopNavDropTarget {
            item: SidebarTopNavItem::ConfigCenter,
            after: true,
        })
    );

    // Dragging RepoHub onto top half of NewSession inserts before NewSession.
    assert_eq!(
        resolve_top_nav_drop_target(
            &visible,
            SidebarTopNavItem::RepoHub,
            SidebarTopNavItem::NewSession,
            false,
            true,
        ),
        Some(SidebarTopNavDropTarget {
            item: SidebarTopNavItem::NewSession,
            after: false,
        })
    );

    // Global nav visibility & ordering are unified under Layout settings:
    // any global top-nav item can be hidden via `set_sidebar_top_nav_item_hidden`
    // (with `RepoHub` kept bidirectionally synchronized with `repo_hub_sidebar_disabled`),
    // and resetting restores default order and visibility.
    let mut sidebar_ui = SidebarUiState::default();
    assert!(sidebar_ui.set_top_nav_item_hidden(SidebarTopNavItem::RepoHub, true));
    assert!(sidebar_ui.repo_hub_sidebar_disabled);
    assert!(sidebar_ui.is_top_nav_item_hidden(SidebarTopNavItem::RepoHub));
    assert!(sidebar_ui.set_top_nav_item_hidden(SidebarTopNavItem::UsageStatistics, true));
    assert!(sidebar_ui.is_top_nav_item_hidden(SidebarTopNavItem::UsageStatistics));
    assert!(sidebar_ui.reset_top_nav_customization());
    assert!(!sidebar_ui.repo_hub_sidebar_disabled);
    assert!(sidebar_ui.is_top_nav_default());

    // Context menu exposes reorder actions, full top-nav reset, per-item
    // hide, and a shortcut to Layout settings, while instance switcher stays
    // outside the reorderable loop.
    let source = crate::app::app_source();
    let menu = source
        .split_once("    fn build_sidebar_top_nav_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar_top_nav("))
        .map(|(body, _)| body)
        .expect("build_sidebar_top_nav_menu should remain inspectable");
    assert!(menu.contains("SidebarTopNavMoveAction::MoveUp"));
    assert!(menu.contains("SidebarTopNavMoveAction::MoveDown"));
    assert!(menu.contains("SidebarTopNavMoveAction::MoveToTop"));
    assert!(menu.contains("SidebarTopNavMoveAction::MoveToBottom"));
    assert!(menu.contains("this.reset_sidebar_top_nav_order(cx)"));
    assert!(menu.contains("this.set_sidebar_top_nav_item_hidden(item, true, cx)"));
    assert!(menu.contains("SettingsSection::Layout"));
}

#[test]
fn unified_multi_instance_switcher_controls_both_projects_and_bots() {
    let source = crate::app::app_source();

    // 1. The Tabs/Grouped layout toggle sits beside the top `All instances`
    //    row rather than inside the Projects-only toolbar.
    let switcher = source
        .split_once("    fn render_sidebar_instance_switcher(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_manager_trigger("))
        .map(|(body, _)| body)
        .expect("render_sidebar_instance_switcher should remain inspectable");
    assert!(
        switcher.contains("self.render_sidebar_multi_instance_layout_button(cx)"),
        "multi-instance layout toggle must sit on the right of the top All instances row"
    );

    let header = source
        .split_once("    fn render_agent_sidebar_header(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session_list("))
        .map(|(body, _)| body)
        .expect("render_agent_sidebar_header should remain inspectable");
    assert!(
        !header.contains("sidebar-multi-instance-layout"),
        "Projects toolbar must no longer own the multi-instance layout toggle"
    );
    assert!(
        !header.contains("render_aggregated_instance_tabs("),
        "Projects header must no longer mount the instance tabs strip below Projects"
    );

    // 2. In Tabs mode, the shared instance tabs strip mounts directly above
    //    the `[ Projects | Bots ]` switcher inside `render_agent_sidebar_top_nav`.
    let top_nav = source
        .split_once("    fn render_agent_sidebar_top_nav(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar_header("))
        .map(|(body, _)| body)
        .expect("render_agent_sidebar_top_nav should remain inspectable");
    let strip_pos = top_nav
        .find("self.render_sidebar_instance_tabs_strip_if_active(cx)")
        .expect("top nav must build the shared instance tabs strip");
    let mode_tabs_pos = top_nav
        .find("self.render_sidebar_mode_tabs(cx)")
        .expect("top nav must still render the Projects | Bots mode tabs");
    assert!(
        strip_pos < mode_tabs_pos,
        "instance tabs strip must appear above the Projects | Bots mode tabs"
    );
    assert!(
        top_nav.contains("this.open_create_bot_for_sidebar_target(cx);"),
        "New Bot top-nav button must target the selected instance tab in Bots mode"
    );

    // 3. Background pumps keep Bot mirrors synchronized for both remote and
    //    parked local runtimes.
    let remote_pump = source
        .split_once("    fn ensure_pooled_sidebar_pump(")
        .and_then(|(_, tail)| tail.split_once("\n    fn schedule_sidebar_mirror_flush("))
        .map(|(body, _)| body)
        .expect("ensure_pooled_sidebar_pump should remain inspectable");
    assert!(remote_pump.contains("fetch_runtime_bot_mirror(&facade)"));
    assert!(remote_pump.contains(".runtime_mirrors"));

    let local_pump = source
        .split_once("    fn ensure_local_background_sidebar_pump(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Switches the sidebar view scope"))
        .map(|(body, _)| body)
        .expect("ensure_local_background_sidebar_pump should remain inspectable");
    assert!(local_pump.contains("fetch_runtime_bot_mirror(&facade)"));
    assert!(local_pump.contains(".runtime_mirrors"));

    // 4. In Tabs + Bots mode, clicking another online instance tab syncs
    //    the right-hand Bot conversation pane. Unread badges on Projects &
    //    Bots tabs scope to the selected instance while unselected instance
    //    tabs surface their own unread pill.
    let select_tab_fn = source
        .split_once("    fn select_sidebar_instance_tab(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Keeps the selected instance tab"))
        .map(|(body, _)| body)
        .expect("select_sidebar_instance_tab should remain inspectable");
    assert!(
        select_tab_fn.contains("bot_wiring::PendingScopedBotTarget::Default"),
        "clicking another online instance tab in Bots mode must switch the right-hand Bot conversation"
    );

    let tabs_fn = source
        .split_once("    fn render_aggregated_instance_tabs(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Renders the body of one instance"))
        .map(|(body, _)| body)
        .expect("render_aggregated_instance_tabs should remain inspectable");
    assert!(
        tabs_fn.contains("unselected_unread_count"),
        "unselected instance tabs must render their unread session pill"
    );

    let projects_unread_fn = source
        .split_once("    pub(super) fn projects_unread_count(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Raises the unread mark"))
        .map(|(body, _)| body)
        .expect("projects_unread_count should remain inspectable");
    assert!(
        projects_unread_fn.contains("self.selected_sidebar_instance_tab_runtime_id()"),
        "projects_unread_count must scope to the selected instance tab in Tabs view"
    );

    let bot_wiring = include_str!("../../bot_wiring.rs");
    let bots_unread_fn = bot_wiring
        .split_once("    pub(super) fn bots_mode_tab_unread_count(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Selects a Bot, direct Topic"))
        .map(|(body, _)| body)
        .expect("bots_mode_tab_unread_count should remain inspectable");
    assert!(
        bots_unread_fn.contains("self.selected_sidebar_instance_tab_runtime_id()"),
        "bots_mode_tab_unread_count must scope to the selected instance tab in Tabs view"
    );
}

#[test]
fn sidebar_drag_preview_avoids_per_pixel_notify_and_uncached_rebuilds() {
    let source = crate::app::app_source();

    let project_preview = source
        .split_once("    fn preview_sidebar_project_reorder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_sidebar_project_drag("))
        .map(|(body, _)| body)
        .expect("preview_sidebar_project_reorder should remain inspectable");
    assert!(
        !project_preview.contains("!next_ids.is_empty()"),
        "project drag preview must not unconditionally notify on every mouse-move pixel"
    );
    assert!(project_preview.contains("if target_changed || preview_changed"));
    assert!(project_preview.contains("if !target_changed &&"));

    let session_preview = source
        .split_once("    fn preview_sidebar_session_reorder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_sidebar_session_drag("))
        .map(|(body, _)| body)
        .expect("preview_sidebar_session_reorder should remain inspectable");
    assert!(
        !session_preview.contains("!next_ids.is_empty()"),
        "session drag preview must not unconditionally notify on every mouse-move pixel"
    );
    assert!(session_preview.contains("if target_changed || preview_changed"));
    assert!(session_preview.contains("if !target_changed &&"));

    let drop_target = source
        .split_once("    fn set_sidebar_organization_drop_target_for_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn set_sidebar_organization_root_drop_target_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("set_sidebar_organization_drop_target_for_runtime should remain inspectable");
    assert!(
        drop_target.contains("self.sidebar_organization_state_for_runtime(&runtime_id)"),
        "drag target validation must borrow organization state instead of deep-cloning SidebarOrganizationView"
    );
    assert!(!drop_target.contains("sidebar_organization_view_for_runtime("));

    let scopes = source
        .split_once("    fn sidebar_session_project_scopes(&self)")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Whether two sidebar rows may be moved together.")
        })
        .map(|(body, _)| body)
        .expect("sidebar_session_project_scopes should remain inspectable");
    assert!(
        scopes.contains("self.sidebar_store.cached_projection(&runtime_id)"),
        "sidebar_session_project_scopes must reuse the cached projection instead of recomputing on every drag move"
    );

    let picker = source
        .split_once("    fn render_sidebar_project_appearance_popover(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("render_sidebar_project_appearance_popover should remain inspectable");
    assert!(
        picker.contains("let panel = is_open.then(|| {"),
        "closed project logo popovers must skip building the 24-button logo picker subtree"
    );
}

#[gpui::test]
fn remote_folder_new_session_defers_move_until_ready_and_preserves_non_focal_folder(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_tokio::init);
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let project_id = ProjectId::parse("project_remote_folder").unwrap();
    let workspace_id = vibex_core::WorkspaceId::parse("workspace_remote_folder").unwrap();
    let session_id = VibexSessionId::parse("session_remote_folder_new").unwrap();
    let folder_id = "folder_target".to_string();

    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            this.runtime_registry
                .runtimes
                .push(phase4_test_registered_runtime("remote-a", "Remote A"));

            // 1. Non-focal folder/group "+" preserves folder_id / group_id across runtime switch.
            this.open_new_session_on_runtime_folder(
                "remote-a".to_string(),
                project_id.clone(),
                folder_id.clone(),
                window,
                cx,
            );
            assert_eq!(
                this.pending_scoped_new_session_runtime.as_deref(),
                Some("remote-a")
            );
            assert_eq!(
                this.pending_scoped_new_session_project.as_ref(),
                Some(&project_id)
            );
            assert_eq!(
                this.pending_scoped_new_session_folder.as_deref(),
                Some(folder_id.as_str())
            );
            assert_eq!(this.pending_scoped_new_session_group, None);
            this.boot_task = None;
            this.runtime_switch_pending = None;

            this.open_new_session_on_runtime_group(
                "remote-a".to_string(),
                project_id.clone(),
                "group_target".to_string(),
                window,
                cx,
            );
            assert_eq!(
                this.pending_scoped_new_session_group.as_deref(),
                Some("group_target")
            );
            assert_eq!(this.pending_scoped_new_session_folder, None);
            this.boot_task = None;
            this.runtime_switch_pending = None;

            // 2. An intermediate remote sidebar snapshot arriving before `SessionReady`
            //    must preserve the deferred local folder placement.
            this.runtime_registry.active_runtime_id = "remote-a".to_string();
            this.activate_sidebar_authority("server:remote-a", cx);
            this.sessions.push(AgentSession {
                id: session_id.clone(),
                title: "New in folder".into(),
                project_id: project_id.clone(),
                workspace_id: workspace_id.clone(),
                workspace_root: "/tmp/remote-folder".into(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: AgentId::parse("codex").unwrap(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 100,
                updated_at_ms: 100,
                last_message_at_ms: 100,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: SessionToolSettings::default(),
                transport: vibex_core::SessionTransport::Acp,
                terminal: None,
            });
            let mut remote_snapshot = vibex_core::RemoteSidebarOrganizationSnapshot {
                revision: 5,
                folders: vec![vibex_core::RemoteSidebarFolder {
                    id: folder_id.clone(),
                    name: "0.2.1".to_string(),
                    project_id: Some(project_id.as_str().to_string()),
                    workspace_id: None,
                    auto_archive_after_days: None,
                }],
                ..Default::default()
            };
            remote_snapshot.collapsed_folder_ids.push(folder_id.clone());
            this.record_pending_remote_new_session_filing(
                "remote-a".to_string(),
                "server:remote-a".to_string(),
                session_id.clone(),
                Some(folder_id.clone()),
                None,
            );
            this.apply_remote_sidebar_organization_snapshot(&remote_snapshot);
            assert_eq!(
                this.ui_state
                    .sidebar
                    .organization
                    .parent_of(&SidebarOrganizationItem::Session(
                        session_id.as_str().to_string()
                    )),
                Some(folder_id.clone()),
                "intermediate remote snapshot must not kick a pending new session out of its target folder"
            );
            assert!(
                !this
                    .ui_state
                    .sidebar
                    .organization
                    .collapsed_folder_ids
                    .contains(&folder_id),
                "target folder must remain expanded for the pending new session"
            );
        });
    });

    let source = crate::app::app_source();
    let file_folder = source
        .split_once("    fn file_new_session_in_folder(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Files a session created from a group row's new-chat action")
        })
        .map(|(body, _)| body)
        .expect("file_new_session_in_folder should remain inspectable");
    assert!(
        file_folder.contains("record_pending_remote_new_session_filing("),
        "pending remote new sessions must defer MoveItems until SessionReady"
    );
    let session_ready = source
        .split_once("\n                    NewSessionCreateSignal::SessionReady(\n")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n                    NewSessionCreateSignal::InitialTurnInterruptSettled(",
            )
        })
        .map(|(body, _)| body)
        .expect("SessionReady handler should remain inspectable");
    assert!(
        session_ready.contains("this.flush_pending_remote_new_session_filings("),
        "SessionReady must flush deferred remote folder/group filings after create_session succeeds"
    );
}

#[gpui::test]
fn remote_composer_queue_edit_tracks_edit_holds_without_clobbering_user_pause(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let session_a = VibexSessionId::parse("session_queue_edit_a").unwrap();
    let session_b = VibexSessionId::parse("session_queue_edit_b").unwrap();
    let runtime = SessionRuntimeSelection::agent_default(
        AgentId::parse("codex").unwrap(),
        vibex_core::AgentAuthContextId::new(),
    );

    workbench.update(cx, |this, _cx| {
        this.composer_queue.push(ComposerQueueMessage {
            id: 10,
            session_id: session_a.clone(),
            desired_runtime: runtime.clone(),
            text: "draft a".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-a".to_string(),
        });
        this.composer_queue.push(ComposerQueueMessage {
            id: 20,
            session_id: session_b.clone(),
            desired_runtime: runtime,
            text: "draft b".to_string(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: "dispatch-b".to_string(),
        });
        assert!(this.active_composer_queue_edit_session_ids().is_empty());

        this.composer_queue_editing_id = Some(10);
        assert_eq!(
            this.active_composer_queue_edit_session_ids(),
            BTreeSet::from([session_a.as_str().to_string()])
        );

        this.composer_queue_editing_id = None;
        this.composer_queue_edit_in_composer = Some(ComposerQueueEditInComposer { message_id: 20 });
        assert_eq!(
            this.active_composer_queue_edit_session_ids(),
            BTreeSet::from([session_b.as_str().to_string()])
        );

        this.composer_queue_edit_in_composer = None;
        assert!(this.active_composer_queue_edit_session_ids().is_empty());
    });

    let source = crate::app::app_source();
    let submit_edit = source
        .split_once("    fn submit_edited_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Remote twin of"))
        .map(|(body, _)| body)
        .expect("submit_edited_composer_queue_message should remain inspectable");
    let set_queued_pos = submit_edit
        .find("RemoteSidebarOrganizationMutation::SetQueuedSend")
        .expect("submit_edited_composer_queue_message must enqueue SetQueuedSend");
    let release_pos = submit_edit
        .rfind("self.sync_remote_composer_queue_edit_holds(cx);")
        .expect("submit_edited_composer_queue_message must release remote edit hold");
    assert!(
        set_queued_pos < release_pos,
        "remote edit hold must be released strictly after SetQueuedSend is enqueued"
    );

    let save_edit = source
        .split_once("    fn save_composer_queue_edit(")
        .and_then(|(_, tail)| tail.split_once("\n    fn cancel_composer_queue_edit("))
        .map(|(body, _)| body)
        .expect("save_composer_queue_edit should remain inspectable");
    let save_set_pos = save_edit
        .find("RemoteSidebarOrganizationMutation::SetQueuedSend")
        .expect("save_composer_queue_edit must enqueue SetQueuedSend");
    let save_release_pos = save_edit
        .rfind("self.sync_remote_composer_queue_edit_holds(cx);")
        .expect("save_composer_queue_edit must release remote edit hold");
    assert!(
        save_set_pos < save_release_pos,
        "inline edit save must release remote edit hold strictly after SetQueuedSend"
    );

    let schedule = include_str!("../../message_schedule.rs");
    let open_sched = schedule
        .split_once("    fn open_message_schedule_editor(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Releases the editor"))
        .map(|(body, _)| body)
        .expect("open_message_schedule_editor should remain inspectable");
    assert!(open_sched.contains("self.sync_remote_composer_queue_edit_holds(cx);"));
    let close_sched = schedule
        .split_once("    fn close_message_schedule_editor(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The clock button"))
        .map(|(body, _)| body)
        .expect("close_message_schedule_editor should remain inspectable");
    assert!(close_sched.contains("self.sync_remote_composer_queue_edit_holds(cx);"));
}

#[gpui::test]
fn remote_instance_tab_click_switches_focal_runtime_while_preserving_aggregated_scope(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_tokio::init);
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let ui_state = DesktopUiStateV1::default();
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        this.runtime_registry
            .runtimes
            .push(phase4_test_registered_runtime("remote-dev", "dev"));
        this.ui_state.sidebar.runtime_scope = vibex_desktop_model::SidebarRuntimeScope::All;
        this.ui_state.sidebar.multi_instance_layout =
            vibex_desktop_model::SidebarMultiInstanceLayout::Tabs;
        this.config_scope.set_override(LOCAL_RUNTIME_ID.to_string());

        // Clicking a remote instance tab (restore_scroll = true) switches focal authority
        // instead of only previewing the sidebar mirror, clears stale config overrides,
        // and preserves `SidebarRuntimeScope::All`.
        this.select_sidebar_instance_tab("remote-dev", true, cx);
        assert_eq!(
            this.sidebar_multi_instance_selected_tab_id.as_deref(),
            Some("remote-dev")
        );
        assert_eq!(this.config_scope.explicit_override, None);
        assert_eq!(
            this.ui_state.sidebar.runtime_scope,
            vibex_desktop_model::SidebarRuntimeScope::All
        );
        assert_eq!(
            this.runtime_switch_pending.as_deref(),
            Some("remote-dev"),
            "clicking a non-focal remote instance tab must initiate switch_to_runtime"
        );

        // Clicking back to the local tab while an offline remote tab is still connecting
        // cancels the pending switch and returns to local immediately.
        this.select_sidebar_instance_tab(LOCAL_RUNTIME_ID, true, cx);
        assert_eq!(this.runtime_switch_pending, None);
        assert_eq!(
            this.sidebar_multi_instance_selected_tab_id.as_deref(),
            Some(LOCAL_RUNTIME_ID)
        );
        assert_eq!(this.runtime_registry.active_runtime_id(), LOCAL_RUNTIME_ID);
        this.boot_task = None;
    });

    let source = crate::app::app_source();
    let top_nav = source
        .split_once("    fn render_agent_sidebar_top_nav(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar_header("))
        .map(|(body, _)| body)
        .expect("render_agent_sidebar_top_nav should remain inspectable");
    assert!(
        top_nav.contains("this.open_new_session_on_runtime(target_rt, window, cx);"),
        "sidebar New Session button must target the selected instance tab in Tabs view"
    );
}

struct AskpassTestHost;

impl Render for AskpassTestHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

#[gpui::test]
fn ssh_askpass_dialog_enter_replies_once_and_preserves_underlying_dialog(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|_| AskpassTestHost);
        gpui_component::Root::new(host, window, cx)
    });
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let request = crate::ssh_connection::command::SshAskpassRequest {
        prompt: "Password:".to_string(),
        destination: "dev@host".to_string(),
        response: tx,
    };
    let secret_input = cx.update(|window, cx| {
        window.open_dialog(cx, |dialog, _, _| dialog.title("Underlying"));
        window.draw(cx).clear(cx);
        open_ssh_askpass_dialog_in_window(request, window, cx)
    });
    cx.update(|window, cx| {
        secret_input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    cx.simulate_input("hunter2");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();

    assert_eq!(rx.try_recv(), Ok(Some("hunter2".to_string())));
    cx.update(|window, cx| {
        assert!(
            window.has_active_dialog(cx),
            "Enter must close only the askpass dialog and preserve the underlying dialog"
        );
        window.close_dialog(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "closing the sentinel dialog must leave no dialogs open"
        );
    });
}

#[gpui::test]
fn ssh_askpass_dialog_escape_replies_none_and_closes(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|_| AskpassTestHost);
        gpui_component::Root::new(host, window, cx)
    });
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let request = crate::ssh_connection::command::SshAskpassRequest {
        prompt: "Password:".to_string(),
        destination: "dev@host".to_string(),
        response: tx,
    };
    let secret_input =
        cx.update(|window, cx| open_ssh_askpass_dialog_in_window(request, window, cx));
    cx.update(|window, cx| {
        secret_input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();

    assert_eq!(rx.try_recv(), Ok(None));
    cx.update(|window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "Escape must close the askpass dialog"
        );
    });
}
