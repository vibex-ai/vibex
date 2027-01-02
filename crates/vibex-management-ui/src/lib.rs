//! Borderless Native Shell (`nsh`) Config Center UI (`vibex-management-ui`).
//!
//! # Phase 1 Scope
//! - Responsive 3-pane borderless tonal shell (`Nav Rail` + `Master List` +
//!   `Detail Workbench`) backed by `vibex-nsh-ui`.
//! - Full MCP workspace (sidebar, detail, validation, agent enablement matrix,
//!   stdio/HTTP/SSE editor, native import, official MCP market & install review).
//! - Full Skills workspace (sidebar, detail, SKILL.md preview, validation,
//!   agent enablement matrix, editor, native import, Skill market & install review).
//! - Full Prompts workspace (sidebar, full-height Markdown editor, `Cmd/Ctrl+S`,
//!   live dirty-state tracking & section-switch confirmation guard).

pub mod agents;
pub mod bridge;
pub mod i18n;
pub mod mcp;
pub mod nav;
pub mod overlays;
pub mod plugins;
pub mod prompts;
pub mod providers;
pub mod shared;
pub mod skills;

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{
    CardGridReveal, NshTheme, StaggeredReveal, apply_ui_font, begin_page_render,
    page_chrome_fade_motion_spec, park_motion_at_start, play_motion_from_start,
    use_bridge_snapshot,
};

pub use bridge::{
    AgentAuthBrowserHandoffView, AgentAuthEnvVarView, AgentAuthMethodView, AgentAuthStatusTone,
    AgentAuthTerminalStatus, AgentAuthTerminalView, AgentAuthView, AgentBuiltinToolAction,
    AgentBuiltinToolState, AgentDefaultSourceView, AgentInstallView, AgentPickerProviderItem,
    AgentPickerRouteGroupItem, AgentProfileModalSubmit, AgentProfileModelItem,
    AgentProviderModalMode, AgentProviderModalTab, AgentProviderModalView,
    AgentProviderProfileItem, AgentRouteGroupItem, AgentSidebarItem, AgentTargetInfo, AgentsSlice,
    CustomAgentSubmit, GatewayDetailTab, GatewayDetailView, GatewayInflightView,
    GatewayLiveRequestView, GatewayLiveSlice, GatewayRequestDayOption, GatewayRouteAttemptView,
    GatewayServedGroupView, GatewaySettingsSubmit, GatewaySettingsView, GatewayTopologyView,
    GatewayUpstreamKeysView, MARKET_PAGE_SIZE, MAX_ROUTE_GROUP_MEMBERS, MAX_SIDEBAR_AGENT_LOGOS,
    ManagementBridge, ManagementCommand, ManagementSnapshot, McpEditorDraftInit, McpEditorSubmit,
    McpSlice, ModelCapabilitySuggestionView, ModelCatalogFooterView, NativeImportCandidateView,
    NativeImportSourceGroupView, NavSummarySlice, PluginDetailTab, PluginMarketSort,
    PluginPermissionRiskTier, PluginThemePreviewBannerView, PluginsSlice, PluginsSubView,
    PresetCategoryKind, PromptEditorDraftInit, PromptsSlice, ProviderAgentBindingView,
    ProviderBehaviourPatch, ProviderCredentialView, ProviderDetailTab, ProviderDetailView,
    ProviderEndpointProbeView, ProviderExtraBodyRow, ProviderFilterKind, ProviderFormSeed,
    ProviderFormSubmit, ProviderHealthTone, ProviderModelEditSubmit, ProviderModelImportCandidate,
    ProviderModelImportModalView, ProviderModelView, ProviderNativeImportModalView,
    ProviderPresetRegionView, ProviderPresetView, ProviderRouteGroupRefView, ProviderSidebarItem,
    ProviderSortKind, ProviderWorkspaceSelection, ProvidersSlice, RankedTrafficRowView,
    RecommendedRouteGroupView, RouteGroupDetailTab, RouteGroupDetailView, RouteGroupFormSeed,
    RouteGroupFormSubmit, RouteGroupMemberSubmit, RouteGroupMemberView, RouteGroupSidebarItem,
    RouteGroupSidebarMember, RoutePaletteProviderView, RoutePaletteSuggestionView,
    RouteRequestOutcomeFilter, RouteTemplateKind, SKILL_BUNDLE_VISIBLE_ROWS,
    SelectedAgentDetailView, SkillEditorDraftInit, SkillEditorSubmit, SkillsSlice,
    TrafficMetricsView, TrafficRangeKind, agent_matches_search, classify_plugin_permission_tier,
    classify_preset_category, format_compact_tokens, group_installed_plugins, market_page_slice,
    market_timestamp_date, mcp_draft_differs_from, mcp_market_command_preview,
    mcp_server_endpoint_summary, nearest_rank_percentile, normalized_prompt_draft,
    parse_mcp_args_lines, parse_mcp_env_lines, parse_mcp_header_lines,
    parse_safe_external_link_host, preset_matches_search, prompt_body_preview,
    prompt_draft_differs_from, provider_matches_filter, provider_matches_search,
    provider_tls_override_locked, reasoning_effort_label, reorder_ids_by_step,
    resource_market_icon_url, route_group_matches_search, served_model_safe_label,
    skill_draft_differs_from, skill_market_repo_url, skill_market_search_query,
    sort_provider_sidebar_items, validate_proxy_url, wire_api_compact_label, wire_api_short_label,
};

use crate::{
    agents::{
        AgentsLocalState,
        provider_modal::{AgentProviderModalLocalState, render_agent_provider_modal},
    },
    mcp::McpLocalState,
    nav::{COMPACT_LAYOUT_MAX_WIDTH, render_top_nav_bar},
    overlays::{
        ConfirmModalState, NativeImportModalLocalState, render_confirm_modal,
        render_native_import_modal,
    },
    plugins::PluginsLocalState,
    prompts::PromptsLocalState,
    providers::ProvidersLocalState,
    skills::SkillsLocalState,
};

/// Root NSH component for the Vibex Config Center.
pub struct ManagementRoot;

impl Component for ManagementRoot {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: (), _scope: Scope<NoEvent>) -> impl IntoElement {
        let (bridge, snap_sig) =
            use_bridge_snapshot::<Arc<ManagementSnapshot>, ManagementCommand>();
        let initial_snap = snap_sig.get_untracked();
        let start_parked = !initial_snap.page_visible || initial_snap.enter_seq > 0;
        let nav_motion = motion();
        let card_reveal = if start_parked {
            StaggeredReveal::new_parked()
        } else {
            StaggeredReveal::new()
        };
        if start_parked {
            park_motion_at_start(&nav_motion, page_chrome_fade_motion_spec());
        }
        provide_context(CardGridReveal(card_reveal));
        let last_enter_seq = stored(0_u64);
        let was_visible = stored(initial_snap.page_visible);
        effect(move || {
            let (enter_seq, page_visible) =
                snap_sig.with(|snap| (snap.enter_seq, snap.page_visible));
            let enter_bumped = enter_seq > 0
                && last_enter_seq.with(|slot| {
                    if *slot == enter_seq {
                        false
                    } else {
                        *slot = enter_seq;
                        true
                    }
                });
            let prev_visible = was_visible.with(|slot| {
                let prev = *slot;
                *slot = page_visible;
                prev
            });
            if !page_visible {
                park_motion_at_start(&nav_motion, page_chrome_fade_motion_spec());
                card_reveal.park();
            } else if enter_bumped {
                play_motion_from_start(&nav_motion, page_chrome_fade_motion_spec());
                card_reveal.play();
            } else if !prev_visible {
                nav_motion.reset();
                card_reveal.reset();
            }
        });
        let agents_local = AgentsLocalState::init();
        let providers_local = ProvidersLocalState::init();
        let mcp_local = McpLocalState::init();
        let skills_local = SkillsLocalState::init();
        let prompts_local = PromptsLocalState::init();
        let plugins_local = PluginsLocalState::init();
        let native_import_local = NativeImportModalLocalState::init();
        let agent_provider_modal_local = AgentProviderModalLocalState::init();
        let confirm_modal: Signal<Option<ConfirmModalState>> = signal(None);
        let root_width: Signal<f32> = signal(1280.0);
        let shell_key: Signal<(
            ManagementSection,
            vibex_nsh_ui::NshLocale,
            vibex_nsh_ui::NshThemePalette,
            vibex_nsh_ui::NshUiAppearance,
        )> = signal((
            initial_snap.active_section,
            initial_snap.locale,
            initial_snap.theme,
            initial_snap.appearance.clone(),
        ));
        let modal_chrome_key: Signal<(
            vibex_nsh_ui::NshLocale,
            vibex_nsh_ui::NshThemePalette,
            vibex_nsh_ui::NshUiAppearance,
        )> = signal((
            initial_snap.locale,
            initial_snap.theme,
            initial_snap.appearance.clone(),
        ));

        let b_main = bridge.clone();
        let b_modal = bridge;

        // Lightweight snapshot sync effect: updates section local state and
        // coarse shell routing outside view evaluation so focused inputs stay
        // mounted and theme transitions never mutate signals mid-render.
        effect(move || {
            let snap = snap_sig.get();
            agents_local.sync_from_snapshot(&snap);
            providers_local.sync_from_snapshot(&snap);
            mcp_local.sync_from_snapshot(&snap);
            if mcp_local.pending_discard_nonce.get_untracked() != snap.mcp.pending_discard_nonce {
                mcp_local
                    .pending_discard_nonce
                    .set(snap.mcp.pending_discard_nonce);
                if let Some(target_section) = snap.mcp.pending_discard_section {
                    confirm_modal.set(Some(ConfirmModalState::DiscardMcpChanges {
                        target_section,
                        name: mcp_local.active_editor_name(&snap),
                    }));
                }
            }
            skills_local.sync_from_snapshot(&snap);
            if skills_local.pending_discard_nonce.get_untracked()
                != snap.skills.pending_discard_nonce
            {
                skills_local
                    .pending_discard_nonce
                    .set(snap.skills.pending_discard_nonce);
                if let Some(target_section) = snap.skills.pending_discard_section {
                    confirm_modal.set(Some(ConfirmModalState::DiscardSkillChanges {
                        target_section,
                        name: skills_local.active_editor_name(&snap),
                    }));
                }
            }
            prompts_local.sync_from_snapshot(&snap);
            if prompts_local.pending_discard_nonce.get_untracked()
                != snap.prompts.pending_discard_nonce
            {
                prompts_local
                    .pending_discard_nonce
                    .set(snap.prompts.pending_discard_nonce);
                if let Some(target_section) = snap.prompts.pending_discard_section {
                    let (prompt_id, prompt_name) = prompts_local.active_prompt_identity(&snap);
                    confirm_modal.set(Some(ConfirmModalState::DiscardPromptChanges {
                        target_section,
                        prompt_id,
                        prompt_name,
                        editor_was_open: prompts_local.editor_open.get_untracked(),
                    }));
                }
            }
            plugins_local.sync_from_snapshot(&snap);
            native_import_local.sync_from_snapshot(&snap);
            agent_provider_modal_local.sync_from_snapshot(&snap);

            let next_key = (
                snap.active_section,
                snap.locale,
                snap.theme,
                snap.appearance.clone(),
            );
            if shell_key.get_untracked() != next_key {
                shell_key.set(next_key);
            }
            let next_modal_chrome = (snap.locale, snap.theme, snap.appearance.clone());
            if modal_chrome_key.get_untracked() != next_modal_chrome {
                modal_chrome_key.set(next_modal_chrome);
            }
        });

        let shell = dynamic(move || {
            let (active_section, locale, palette, appearance) = shell_key.get();
            let section_scope = match active_section {
                ManagementSection::Agents => 1,
                ManagementSection::Providers | ManagementSection::Gateway => 2,
                ManagementSection::Mcp => 3,
                ManagementSection::Skills => 4,
                ManagementSection::PromptsHooks => 5,
                ManagementSection::Plugins => 6,
                _ => 7,
            };
            begin_page_render(section_scope, false);

            let theme = NshTheme::from_palette(palette);
            let b_nav = b_main.clone();
            let top_nav = dynamic(move || {
                let snap = snap_sig.get();
                let width = root_width.get();
                let compact_stacked = width < COMPACT_LAYOUT_MAX_WIDTH;
                let b_reset = b_nav.clone();
                render_top_nav_bar(
                    &snap,
                    compact_stacked,
                    mcp_local,
                    skills_local,
                    prompts_local,
                    confirm_modal,
                    providers_local.detail_open,
                    theme,
                    b_nav.clone(),
                    move |section| match section {
                        ManagementSection::Agents => {
                            b_reset.send(ManagementCommand::CloseAgentDetail);
                            b_reset.send(ManagementCommand::CloseCustomAgentEditor);
                        }
                        ManagementSection::Providers | ManagementSection::Gateway => {
                            providers_local.detail_open.set(false);
                            b_reset.send(ManagementCommand::CancelCreateProviderPage);
                            b_reset.send(ManagementCommand::CancelCreateRouteGroupPage);
                        }
                        ManagementSection::Mcp => {
                            mcp_local.detail_id.set(None);
                            mcp_local.discard_draft();
                            b_reset.send(ManagementCommand::SetMcpDirty { dirty: false });
                            b_reset.send(ManagementCommand::CloseMcpEditor);
                            b_reset.send(ManagementCommand::CloseMcpImport);
                            b_reset.send(ManagementCommand::CancelMcpMarketInstall);
                        }
                        ManagementSection::Skills => {
                            skills_local.detail_id.set(None);
                            skills_local.discard_draft();
                            b_reset.send(ManagementCommand::SetSkillDirty { dirty: false });
                            b_reset.send(ManagementCommand::CloseSkillEditor);
                            b_reset.send(ManagementCommand::CloseSkillImport);
                            b_reset.send(ManagementCommand::CancelSkillMarketInstall);
                        }
                        ManagementSection::PromptsHooks => {
                            prompts_local.discard_draft();
                            b_reset.send(ManagementCommand::SetPromptDirty { dirty: false });
                        }
                        ManagementSection::Plugins => {
                            b_reset.send(ManagementCommand::ClosePluginDetail);
                            b_reset.send(ManagementCommand::ClosePluginImportModal);
                        }
                        _ => {}
                    },
                )
            });

            let b_ws = b_main.clone();
            let canvas_view: AnyElement = match active_section {
                ManagementSection::Agents => dynamic(move || {
                    let snap = snap_sig.get();
                    let workbench_width = compute_workbench_width(root_width.get());
                    agents::render_agents_workbench(
                        snap,
                        agents_local,
                        confirm_modal,
                        workbench_width,
                        theme,
                        b_ws.clone(),
                    )
                })
                .into_element(),
                ManagementSection::Providers | ManagementSection::Gateway => dynamic(move || {
                    let snap = snap_sig.get();
                    let workbench_width = compute_workbench_width(root_width.get());
                    providers::render_providers_workbench(
                        snap,
                        providers_local,
                        confirm_modal,
                        workbench_width,
                        theme,
                        b_ws.clone(),
                    )
                })
                .into_element(),
                ManagementSection::Mcp => mcp::render_mcp_workbench_live(
                    snap_sig,
                    mcp_local,
                    confirm_modal,
                    root_width,
                    locale,
                    theme,
                    b_ws,
                ),
                ManagementSection::Skills => skills::render_skills_workbench_live(
                    snap_sig,
                    skills_local,
                    confirm_modal,
                    root_width,
                    locale,
                    theme,
                    b_ws,
                ),
                ManagementSection::PromptsHooks => prompts::render_prompts_workbench_live(
                    snap_sig,
                    prompts_local,
                    confirm_modal,
                    root_width,
                    locale,
                    theme,
                    b_ws,
                ),
                ManagementSection::Plugins => plugins::render_plugins_workbench_live(
                    snap_sig,
                    plugins_local,
                    root_width,
                    locale,
                    theme,
                    b_ws,
                ),
                _ => view().size(px(0.0)).into_element(),
            };

            let workspace = view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_hidden()
                .child(canvas_view);

            let body = view()
                .size_full()
                .flex_col()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .child(view().w_full().bind_motion(&nav_motion).child(top_nav))
                .child(workspace);

            let container = apply_ui_font(
                view()
                    .size_full()
                    .bg(theme.canvas_bg)
                    .text_color(theme.fg)
                    .on_layout(move |bounds: &Bounds<Points>| {
                        let w = bounds.size.width.0;
                        if w.is_finite() && w > 0.0 && (root_width.get_untracked() - w).abs() >= 2.0
                        {
                            root_width.set(w);
                        }
                    })
                    .child(body),
                &appearance,
            );

            container.into_element()
        });

        let b_confirm = b_modal.clone();
        let confirm_layer = dynamic(move || {
            if confirm_modal.get().is_none() {
                return view().size(px(0.0)).into_element();
            }
            let (locale, palette, appearance) = modal_chrome_key.get();
            let theme = NshTheme::from_palette(palette);
            apply_ui_font(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::BoxNone)
                    .text_color(theme.fg)
                    .child(render_confirm_modal(
                        confirm_modal,
                        mcp_local,
                        skills_local,
                        prompts_local,
                        providers_local.detail_open,
                        locale,
                        theme,
                        b_confirm.clone(),
                    )),
                &appearance,
            )
            .into_element()
        });

        let b_native = b_modal.clone();
        let native_import_layer = dynamic(move || {
            if !native_import_local.open.get() {
                return view().size(px(0.0)).into_element();
            }
            let (locale, palette, appearance) = modal_chrome_key.get();
            let theme = NshTheme::from_palette(palette);
            apply_ui_font(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::BoxNone)
                    .text_color(theme.fg)
                    .child(render_native_import_modal(
                        native_import_local,
                        locale,
                        theme,
                        b_native.clone(),
                    )),
                &appearance,
            )
            .into_element()
        });

        let b_agent_modal = b_modal.clone();
        let agent_provider_modal_layer = dynamic(move || {
            if !agent_provider_modal_local.open.get() {
                return view().size(px(0.0)).into_element();
            }
            let (locale, palette, appearance) = modal_chrome_key.get();
            let theme = NshTheme::from_palette(palette);
            apply_ui_font(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::BoxNone)
                    .text_color(theme.fg)
                    .child(render_agent_provider_modal(
                        agent_provider_modal_local,
                        locale,
                        theme,
                        b_agent_modal.clone(),
                    )),
                &appearance,
            )
            .into_element()
        });

        let b_provider_modal = b_modal;
        let provider_overlay_layer = dynamic(move || {
            if !providers_local.import_modal_open.get() {
                return view().size(px(0.0)).into_element();
            }
            let (locale, palette, appearance) = modal_chrome_key.get();
            let theme = NshTheme::from_palette(palette);
            apply_ui_font(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::BoxNone)
                    .text_color(theme.fg)
                    .child(providers::render_providers_overlays(
                        providers_local,
                        locale,
                        theme,
                        b_provider_modal.clone(),
                    )),
                &appearance,
            )
            .into_element()
        });

        let modal_layer = view()
            .absolute()
            .inset(px(0.0))
            .pointer_events(PointerEvents::BoxNone)
            .child(provider_overlay_layer)
            .child(agent_provider_modal_layer)
            .child(native_import_layer)
            .child(confirm_layer);

        view()
            .size_full()
            .relative()
            .child(shell)
            .child(modal_layer)
    }
}

/// Returns true for Config Center sections that use the unified full-canvas
/// overview → detail workbench layout (all five sections).
pub fn is_single_canvas_section(section: ManagementSection) -> bool {
    matches!(
        section,
        ManagementSection::Agents
            | ManagementSection::Providers
            | ManagementSection::Gateway
            | ManagementSection::Mcp
            | ManagementSection::Skills
            | ManagementSection::PromptsHooks
            | ManagementSection::Plugins
    )
}

/// Computes the available horizontal width for a single-canvas workbench pane
/// inside the top-bar shell.
pub fn compute_workbench_width(root_width: f32) -> f32 {
    root_width.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        McpMarketEntry, McpMarketTransportFilter, McpServer, McpServerId, McpServerScopeKind,
        McpServerStatus, McpServerTransportKind, Prompt, PromptId, PromptKind, PromptScopeKind,
        PromptStatus, SkillMarketEntry,
    };
    use vibex_nsh_ui::{NshLocale, card_grid_columns};

    #[test]
    fn single_canvas_sections_skip_secondary_sidebar_and_cap_grid_columns() {
        assert!(is_single_canvas_section(ManagementSection::Agents));
        assert!(is_single_canvas_section(ManagementSection::Providers));
        assert!(is_single_canvas_section(ManagementSection::Gateway));
        assert!(is_single_canvas_section(ManagementSection::Mcp));
        assert!(is_single_canvas_section(ManagementSection::Skills));
        assert!(is_single_canvas_section(ManagementSection::PromptsHooks));
        assert!(is_single_canvas_section(ManagementSection::Plugins));

        // Top-bar shell gives all five sections full viewport width
        assert_eq!(compute_workbench_width(700.0), 700.0);
        assert_eq!(compute_workbench_width(960.0), 960.0);
        assert_eq!(compute_workbench_width(1440.0), 1440.0);
        // Ultra-wide 4K viewport still clamps inside 1120px stage (1064px inner) → strictly 3 columns max
        let ultrawide_stage = (compute_workbench_width(3840.0)
            .min(shared::WORKBENCH_STAGE_MAX_WIDTH)
            - shared::STAGE_HORIZONTAL_PADDING * 2.0)
            .max(0.0);
        assert_eq!(card_grid_columns(ultrawide_stage), 3);
    }

    #[test]
    fn mcp_installed_transport_filter_distinguishes_local_and_remote() {
        let mk = |name: &str, transport: McpServerTransportKind| McpServer {
            id: McpServerId::new(),
            display_name: name.into(),
            transport_kind: transport,
            scope_kind: McpServerScopeKind::User,
            project_id: None,
            workspace_id: None,
            status: McpServerStatus::Enabled,
            command: (transport == McpServerTransportKind::Stdio).then(|| "npx".into()),
            args: vec![],
            url: (transport != McpServerTransportKind::Stdio)
                .then(|| "https://mcp.example.com/sse".into()),
            env: vec![],
            headers: vec![],
            description: None,
            tags: vec![],
            agent_matrix: vec![],
            provider_matrix: vec![],
            secret_references: vec![],
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };
        let servers = vec![
            mk("Local FS", McpServerTransportKind::Stdio),
            mk("Remote HTTP", McpServerTransportKind::Http),
            mk("Remote SSE", McpServerTransportKind::Sse),
        ];

        assert_eq!(
            mcp::filter_mcp_servers_with_transport(&servers, "", None).len(),
            3
        );
        let local = mcp::filter_mcp_servers_with_transport(
            &servers,
            "",
            Some(McpMarketTransportFilter::Local),
        );
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].display_name, "Local FS");

        let remote = mcp::filter_mcp_servers_with_transport(
            &servers,
            "",
            Some(McpMarketTransportFilter::Remote),
        );
        assert_eq!(remote.len(), 2);
    }

    #[test]
    fn mcp_catalog_card_origin_footnote_prefers_host_then_author_then_package() {
        let mut entry = McpMarketEntry {
            id: "test".into(),
            name: "Test".into(),
            description: None,
            homepage: None,
            transport: McpServerTransportKind::Http,
            command: None,
            args: vec![],
            url: Some("https://ac.compare/mcp/v1?foo=bar".into()),
            env: vec![],
            version: Some("1.0.0".into()),
            author: Some("acme".into()),
            repository: None,
            package_kind: Some("npm".into()),
            status: None,
            updated_at: None,
            icon_url: None,
        };
        assert_eq!(
            mcp::market::mcp_card_origin_footnote(&entry),
            "HTTP · ac.compare"
        );

        entry.url = None;
        entry.transport = McpServerTransportKind::Stdio;
        assert_eq!(
            mcp::market::mcp_card_origin_footnote(&entry),
            "stdio · acme"
        );

        entry.author = None;
        assert_eq!(mcp::market::mcp_card_origin_footnote(&entry), "stdio · npm");

        entry.package_kind = None;
        assert_eq!(mcp::market::mcp_card_origin_footnote(&entry), "stdio");
    }

    #[test]
    fn agents_search_and_reorder_helpers_behave_consistently() {
        let item = AgentSidebarItem {
            id: "claude-code".into(),
            label: "Claude Code".into(),
            description: Some("Anthropic coding CLI".into()),
            added: true,
            enabled: true,
            installed: true,
            managed: true,
            is_custom: false,
            install_status: vibex_core::AgentInstallStatus::Installed,
            managed_status: vibex_core::AgentManagedInstallStatus::Installed,
            status_label: "Enabled".into(),
            supports_model_providers: true,
            provider_profile_count: 2,
            show_install_prompt: false,
            pending: false,
            update_pinned: false,
            update_suppressed: false,
            tools: vec![],
        };
        assert!(agent_matches_search(&item, ""));
        assert!(agent_matches_search(&item, "claude"));
        assert!(agent_matches_search(&item, "anthropic"));
        assert!(!agent_matches_search(&item, "codex"));

        let mut pinned_update = item.clone();
        pinned_update.managed_status = vibex_core::AgentManagedInstallStatus::UpdateAvailable;
        assert!(crate::agents::has_agent_update(&pinned_update));
        pinned_update.update_pinned = true;
        assert!(!crate::agents::has_agent_update(&pinned_update));

        let mut skipped_update = item.clone();
        skipped_update.managed_status = vibex_core::AgentManagedInstallStatus::UpdateAvailable;
        skipped_update.update_suppressed = true;
        assert!(!crate::agents::has_agent_update(&skipped_update));

        let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(reorder_ids_by_step(&ids, 0, true), None);
        assert_eq!(reorder_ids_by_step(&ids, 2, false), None);
        assert_eq!(
            reorder_ids_by_step(&ids, 1, true),
            Some(vec!["b".to_string(), "a".to_string(), "c".to_string()])
        );
        assert_eq!(
            reorder_ids_by_step(&ids, 1, false),
            Some(vec!["a".to_string(), "c".to_string(), "b".to_string()])
        );
    }

    #[test]
    fn agents_overview_partitions_enabled_first_and_filters_tabs_and_updates() {
        let mk = |id: &str,
                  label: &str,
                  added: bool,
                  enabled: bool,
                  is_custom: bool,
                  managed_status: vibex_core::AgentManagedInstallStatus| {
            AgentSidebarItem {
                id: id.into(),
                label: label.into(),
                description: None,
                added,
                enabled,
                installed: added,
                managed: !is_custom,
                is_custom,
                install_status: vibex_core::AgentInstallStatus::Installed,
                managed_status,
                status_label: if enabled { "Enabled" } else { "Available" }.into(),
                supports_model_providers: true,
                provider_profile_count: 1,
                show_install_prompt: false,
                pending: false,
                update_pinned: false,
                update_suppressed: false,
                tools: vec![],
            }
        };

        let items = vec![
            mk(
                "claude",
                "Claude Code",
                true,
                true,
                false,
                vibex_core::AgentManagedInstallStatus::UpdateAvailable,
            ),
            mk(
                "codex",
                "Codex CLI",
                true,
                false,
                false,
                vibex_core::AgentManagedInstallStatus::Installed,
            ),
            mk(
                "custom-acp",
                "Custom ACP",
                true,
                true,
                true,
                vibex_core::AgentManagedInstallStatus::External,
            ),
            mk(
                "gemini",
                "Gemini CLI",
                false,
                false,
                false,
                vibex_core::AgentManagedInstallStatus::NotInstalled,
            ),
        ];

        // "All" tab partitions enabled agents into top group and remaining into available group
        let all = agents::filter_agent_items(&items, "", false, false);
        let (enabled, available) = agents::partition_agent_groups(&all);
        assert_eq!(
            enabled.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["claude", "custom-acp"]
        );
        assert_eq!(
            available.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["codex", "gemini"]
        );

        // "Enabled" tab excludes disabled and unadded agents
        let only_enabled = agents::filter_agent_items(&items, "", true, false);
        assert_eq!(only_enabled.len(), 2);

        // Updates filter narrows to agents with UpdateAvailable
        let updates = agents::filter_agent_items(&items, "", false, true);
        assert_eq!(
            updates.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["claude"]
        );

        // Fallback summary covers custom, managed, and local CLI cleanly
        assert!(
            agents::agent_card_summary(&items[2], NshLocale::En).contains("Custom ACP"),
            "custom agents should render a clear local ACP summary"
        );
        assert!(
            agents::agent_card_summary(&items[0], NshLocale::En).contains("Vibex-managed"),
            "managed agents without description should render a managed summary"
        );
    }

    #[test]
    fn mcp_editor_parsers_handle_args_env_and_headers() {
        assert_eq!(
            parse_mcp_args_lines(" -y \n\n@org/server\n--port=3000\n"),
            vec!["-y", "@org/server", "--port=3000"]
        );

        let envs = parse_mcp_env_lines("# comment\nAPI_KEY=abc=123\nEMPTY=\nINVALID\n");
        assert_eq!(envs.len(), 2);
        assert_eq!(envs[0].name, "API_KEY");
        assert_eq!(envs[0].value, "abc=123");
        assert_eq!(envs[1].name, "EMPTY");
        assert_eq!(envs[1].value, "");

        let headers =
            parse_mcp_header_lines("# comment\nAuthorization: Bearer tok\nX-Custom = value\n\n")
                .expect("valid headers");
        assert_eq!(headers.len(), 2);
        assert_eq!(headers[0].name, "Authorization");
        assert_eq!(headers[0].value, "Bearer tok");
        assert_eq!(headers[1].name, "X-Custom");
        assert_eq!(headers[1].value, "value");

        assert_eq!(parse_mcp_header_lines("Good: ok\nBadLine\n"), Err(2));
    }

    #[test]
    fn prompt_dirty_and_normalization_match_desktop_contract() {
        let saved = Prompt {
            id: PromptId::new(),
            display_name: "Review".into(),
            kind: PromptKind::ReusablePrompt,
            status: PromptStatus::Enabled,
            scope_kind: PromptScopeKind::User,
            project_id: None,
            workspace_id: None,
            body: "Check diff".into(),
            description: None,
            tags: vec![],
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };

        assert!(!prompt_draft_differs_from(None, "   ", "", NshLocale::En));
        assert!(prompt_draft_differs_from(None, "Draft", "", NshLocale::En));
        assert!(!prompt_draft_differs_from(
            Some(&saved),
            "Review",
            "Check diff",
            NshLocale::En
        ));
        assert!(prompt_draft_differs_from(
            Some(&saved),
            "Review",
            "Check diff carefully",
            NshLocale::En
        ));

        let (name, body) = normalized_prompt_draft("  ", " ", NshLocale::ZhCn);
        assert_eq!(name, "可复用提示词");
        assert_eq!(body, "请检查当前工作区。");

        // Opening an existing prompt verbatim — including trailing newlines,
        // CRLF line endings, or an empty body — must never report dirty.
        let mut with_newline = saved.clone();
        with_newline.body = "# Summarize\n\nCheck diff.\n".into();
        assert!(!prompt_draft_differs_from(
            Some(&with_newline),
            &with_newline.display_name,
            &with_newline.body,
            NshLocale::ZhCn
        ));
        let mut with_crlf = saved.clone();
        with_crlf.body = "Line 1\r\nLine 2\r\n".into();
        assert!(!prompt_draft_differs_from(
            Some(&with_crlf),
            &with_crlf.display_name,
            "Line 1\nLine 2\n",
            NshLocale::En
        ));
        let mut empty_body = saved;
        empty_body.body.clear();
        assert!(!prompt_draft_differs_from(
            Some(&empty_body),
            &empty_body.display_name,
            "",
            NshLocale::ZhCn
        ));
    }

    #[test]
    fn mcp_and_skill_dirty_detection_ignores_crlf_and_tracks_real_edits() {
        let mcp_base = McpEditorDraftInit {
            editing_id: Some("mcp_1".into()),
            transport: McpServerTransportKind::Stdio,
            scope: McpServerScopeKind::User,
            name: "GitHub MCP".into(),
            command: "npx".into(),
            args_text: "-y\r\n@modelcontextprotocol/server-github\r\n".into(),
            url: String::new(),
            env_text: "GITHUB_TOKEN=abc\r\n".into(),
            headers_text: "Authorization: Bearer tok\r\n".into(),
            description: "GitHub tools".into(),
        };
        assert!(!mcp_draft_differs_from(&mcp_base, &mcp_base));

        let mut mcp_lf = mcp_base.clone();
        mcp_lf.args_text = "-y\n@modelcontextprotocol/server-github\n".into();
        mcp_lf.env_text = "GITHUB_TOKEN=abc\n".into();
        mcp_lf.headers_text = "Authorization: Bearer tok\n".into();
        assert!(!mcp_draft_differs_from(&mcp_base, &mcp_lf));

        let mut mcp_edited = mcp_base.clone();
        mcp_edited.command = "uvx".into();
        assert!(mcp_draft_differs_from(&mcp_base, &mcp_edited));
        mcp_edited.command = "npx".into();
        assert!(!mcp_draft_differs_from(&mcp_base, &mcp_edited));

        let skill_base = SkillEditorDraftInit {
            editing_id: Some("skill_1".into()),
            name: "Code Review".into(),
            description: "Review checklist".into(),
            body: "# Checklist\r\n\r\n- Check tests\r\n".into(),
        };
        assert!(!skill_draft_differs_from(&skill_base, &skill_base));

        let mut skill_lf = skill_base.clone();
        skill_lf.body = "# Checklist\n\n- Check tests\n".into();
        assert!(!skill_draft_differs_from(&skill_base, &skill_lf));

        let mut skill_edited = skill_base.clone();
        skill_edited.body = "# Checklist\n\n- Check tests\n- Check clippy\n".into();
        assert!(skill_draft_differs_from(&skill_base, &skill_edited));
        skill_edited.body = skill_base.body.clone();
        assert!(!skill_draft_differs_from(&skill_base, &skill_edited));
    }

    #[test]
    fn market_helpers_handle_paging_queries_dates_and_command_preview() {
        assert_eq!(skill_market_search_query(""), None);
        assert_eq!(skill_market_search_query("a"), None);
        assert_eq!(skill_market_search_query("ab"), Some("ab".to_string()));

        let items: Vec<usize> = (1..=45).collect();
        assert_eq!(market_page_slice(&items, 1, 20).len(), 20);
        assert_eq!(market_page_slice(&items, 2, 20)[0], 21);
        assert_eq!(market_page_slice(&items, 3, 20), &[41, 42, 43, 44, 45]);
        assert!(market_page_slice(&items, 4, 20).is_empty());

        assert_eq!(
            market_timestamp_date("2026-12-18T14:22:00Z"),
            Some("2026-12-18")
        );
        assert_eq!(market_timestamp_date("invalid"), None);

        let entry = McpMarketEntry {
            id: "test".into(),
            name: "Test".into(),
            description: None,
            homepage: None,
            transport: McpServerTransportKind::Stdio,
            command: Some("npx".into()),
            args: vec!["-y".into(), "my server".into()],
            url: None,
            env: vec![],
            version: None,
            author: None,
            repository: None,
            package_kind: None,
            status: None,
            updated_at: None,
            icon_url: None,
        };
        assert_eq!(mcp_market_command_preview(&entry), "npx -y \"my server\"");

        let skill = SkillMarketEntry {
            id: "owner/repo/skill".into(),
            source: "owner/repo".into(),
            slug: "skill".into(),
            name: "Skill".into(),
            summary: None,
            installs: 1200,
            official: true,
            icon_url: None,
        };
        assert_eq!(
            skill_market_repo_url(&skill).as_deref(),
            Some("https://github.com/owner/repo")
        );
    }

    #[test]
    fn resource_icon_tag_extraction_handles_market_icon_prefix() {
        let tags = vec![
            "other".to_string(),
            "market-icon:https://example.com/icon.png".to_string(),
        ];
        assert_eq!(
            resource_market_icon_url(&tags),
            Some("https://example.com/icon.png")
        );
        assert_eq!(resource_market_icon_url(&["market-icon: ".into()]), None);
    }

    #[test]
    fn provider_sorting_keeps_favorites_first_across_all_modes() {
        let mk = |id: &str,
                  name: &str,
                  updated: i64,
                  agents: usize,
                  health: ProviderHealthTone,
                  fav: bool| ProviderSidebarItem {
            id: id.into(),
            display_name: name.into(),
            brand_identity: id.into(),
            enabled: true,
            favorite: fav,
            needs_key: false,
            has_enabled_model: true,
            route_groups_only: false,
            updated_at_ms: updated,
            health_tone: health,
            health_label: "OK".into(),
            endpoint_url: "https://api.example.com/v1".into(),
            wire_api: Some(vibex_core::ProviderModelWireApi::OpenaiChatCompletions),
            primary_model: Some("m1".into()),
            model_ids: vec!["m1".into()],
            key_names: vec!["k1".into()],
            bound_agent_ids: (0..agents).map(|i| format!("a{i}")).collect(),
        };
        let items = vec![
            mk("a", "Alpha", 100, 1, ProviderHealthTone::Pass, false),
            mk("z", "Zeta", 50, 0, ProviderHealthTone::Unknown, true),
            mk("m", "Mid", 200, 3, ProviderHealthTone::Fail, false),
        ];

        for sort in [
            ProviderSortKind::Name,
            ProviderSortKind::RecentlyUpdated,
            ProviderSortKind::MostAgents,
            ProviderSortKind::Health,
        ] {
            let mut copy = items.clone();
            sort_provider_sidebar_items(&mut copy, sort);
            assert_eq!(copy[0].id, "z", "favorite must lead for sort {sort:?}");
        }

        let mut by_agents = items.clone();
        sort_provider_sidebar_items(&mut by_agents, ProviderSortKind::MostAgents);
        assert_eq!(by_agents[1].id, "m");
        assert_eq!(by_agents[2].id, "a");

        let mut by_health = items;
        sort_provider_sidebar_items(&mut by_health, ProviderSortKind::Health);
        assert_eq!(by_health[1].id, "m");
        assert_eq!(by_health[2].id, "a");
    }

    #[test]
    fn provider_domain_helpers_enforce_preset_proxy_tls_and_percentiles() {
        assert_eq!(
            classify_preset_category("custom", true, false, "https://api.example.com"),
            PresetCategoryKind::UserDefined
        );
        assert_eq!(
            classify_preset_category("ollama", false, true, "http://127.0.0.1:11434/v1"),
            PresetCategoryKind::Local
        );
        assert_eq!(
            classify_preset_category("openrouter", false, false, "https://openrouter.ai/api/v1"),
            PresetCategoryKind::Relay
        );
        assert_eq!(
            classify_preset_category("openai", false, false, "https://api.openai.com/v1"),
            PresetCategoryKind::Vendor
        );

        assert!(validate_proxy_url("").is_ok());
        assert!(validate_proxy_url("http://127.0.0.1:7890").is_ok());
        assert!(validate_proxy_url("https://proxy.corp:443").is_ok());
        assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("socks5h://localhost:1080").is_ok());
        assert!(validate_proxy_url("ftp://example.com").is_err());
        assert!(validate_proxy_url("http://").is_err());
        assert!(validate_proxy_url("http://has space").is_err());

        assert!(provider_tls_override_locked(
            Some("openai"),
            Some("official")
        ));
        assert!(provider_tls_override_locked(Some("openrouter"), None));
        assert!(!provider_tls_override_locked(Some("ollama"), Some("local")));
        assert!(!provider_tls_override_locked(None, None));

        assert_eq!(nearest_rank_percentile(vec![], 0.5), None);
        assert_eq!(nearest_rank_percentile(vec![42], 0.5), Some(42));
        assert_eq!(
            nearest_rank_percentile(vec![10, 20, 30, 40, 50], 0.5),
            Some(30)
        );
        assert_eq!(
            nearest_rank_percentile(vec![10, 20, 30, 40, 50], 0.95),
            Some(50)
        );
    }

    #[test]
    fn route_stage_canvas_math_and_replay_support_reduced_motion() {
        use crate::providers::route_stage_canvas::{
            ReplayDotState, StagePoint, build_replay_schedule, ease_in_out_sine, eval_replay_dot,
            sample_cubic_bezier, shake_offset_px,
        };

        assert!((ease_in_out_sine(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_in_out_sine(0.5) - 0.5).abs() < 1e-6);
        assert!((ease_in_out_sine(1.0) - 1.0).abs() < 1e-6);

        let mid = sample_cubic_bezier(
            StagePoint { x: 0.0, y: 0.0 },
            StagePoint { x: 0.0, y: 100.0 },
            StagePoint { x: 100.0, y: 100.0 },
            StagePoint { x: 100.0, y: 0.0 },
            0.5,
        );
        assert!((mid.x - 50.0).abs() < 1e-4);
        assert!((mid.y - 75.0).abs() < 1e-4);

        assert_eq!(shake_offset_px(0.0), 0.0);
        assert_eq!(shake_offset_px(450.0), 0.0);
        assert!(shake_offset_px(40.0).abs() > 0.0);

        let schedule = build_replay_schedule(&[0, 1], true, false);
        assert!(schedule.legs.len() >= 4);
        assert_eq!(schedule.reveals_ms.len(), 2);
        assert!(schedule.legs[1].start_ms >= schedule.legs[0].end_ms);

        // Normal motion: travelling dot during first outbound leg.
        let moving = eval_replay_dot(&schedule, schedule.legs[0].start_ms + 100.0);
        assert!(matches!(moving, ReplayDotState::Moving { .. }));

        // Reduced motion (`still = true`): immediately settled with all attempts revealed.
        let still_schedule = build_replay_schedule(&[0, 1], true, true);
        assert!(still_schedule.legs.is_empty());
        assert_eq!(still_schedule.reveals_ms, vec![0.0, 0.0]);
        assert_eq!(
            eval_replay_dot(&still_schedule, 0.0),
            ReplayDotState::Settled
        );
    }

    #[test]
    fn provider_workbench_forbids_price_cost_and_quota_displays() {
        let sources: &[(&str, &str)] = &[
            ("providers/mod.rs", include_str!("providers/mod.rs")),
            ("providers/sidebar.rs", include_str!("providers/sidebar.rs")),
            ("providers/create.rs", include_str!("providers/create.rs")),
            (
                "providers/provider_form.rs",
                include_str!("providers/provider_form.rs"),
            ),
            (
                "providers/model_editor.rs",
                include_str!("providers/model_editor.rs"),
            ),
            (
                "providers/provider_detail.rs",
                include_str!("providers/provider_detail.rs"),
            ),
            (
                "providers/route_group.rs",
                include_str!("providers/route_group.rs"),
            ),
            (
                "providers/route_stage_canvas.rs",
                include_str!("providers/route_stage_canvas.rs"),
            ),
            (
                "providers/routes_table.rs",
                include_str!("providers/routes_table.rs"),
            ),
            ("providers/gateway.rs", include_str!("providers/gateway.rs")),
        ];
        let forbidden = [
            "USD",
            "$/1M",
            "input_price",
            "output_price",
            "remaining_quota",
            "remaining %",
            "credit balance",
        ];
        for (name, src) in sources {
            for token in forbidden {
                assert!(
                    !src.contains(token),
                    "{name} must not display pricing/quota/balance marker `{token}` per provider-workbench.md"
                );
            }
        }
    }

    #[test]
    fn provider_json_and_model_editor_helpers_enforce_contracts() {
        use crate::providers::model_editor::{parse_efforts_csv, parse_optional_positive_u64};
        use crate::providers::provider_detail::{
            merge_scope_proxy_url, validate_overrides_json, validate_scope_proxy_json,
        };
        use vibex_core::ProviderReasoningEffortLevel;
        use vibex_nsh_ui::NshLocale;

        // Scope proxy URL merge preserves `models` and uses camelCase `proxyUrl`.
        let merged = merge_scope_proxy_url(
            r#"{"models":{"gpt-4o":{"proxyUrl":"http://old:8080"}}}"#,
            Some("http://127.0.0.1:7890"),
        );
        let parsed: serde_json::Value = serde_json::from_str(&merged).expect("valid json");
        assert_eq!(parsed["proxyUrl"], "http://127.0.0.1:7890");
        assert_eq!(parsed["models"]["gpt-4o"]["proxyUrl"], "http://old:8080");

        let cleared = merge_scope_proxy_url(&merged, None);
        let cleared_val: serde_json::Value = serde_json::from_str(&cleared).expect("valid json");
        assert!(cleared_val.get("proxyUrl").is_none());
        assert!(cleared_val.get("models").is_some());

        assert!(validate_scope_proxy_json("", NshLocale::En).is_ok());
        assert!(validate_scope_proxy_json(&merged, NshLocale::En).is_ok());
        assert!(validate_scope_proxy_json("not-json", NshLocale::En).is_err());
        assert!(validate_scope_proxy_json("[]", NshLocale::En).is_err());

        assert!(validate_overrides_json("", NshLocale::En).is_ok());
        assert!(
            validate_overrides_json(r#"{"modelAliases":{"fast":"gpt-4o-mini"}}"#, NshLocale::En)
                .is_ok()
        );
        assert!(validate_overrides_json("[]", NshLocale::En).is_err());

        // Positive integer validation for context window / max output.
        assert_eq!(parse_optional_positive_u64(""), Ok(None));
        assert_eq!(parse_optional_positive_u64(" 128000 "), Ok(Some(128000)));
        assert_eq!(parse_optional_positive_u64("0"), Err(()));
        assert_eq!(parse_optional_positive_u64("abc"), Err(()));

        // Reasoning efforts parser handles both `level` and `level=wire` tokens.
        assert_eq!(
            parse_efforts_csv("low, high=high_thinking, xhigh=extra_high"),
            vec![
                ProviderReasoningEffortLevel::Low,
                ProviderReasoningEffortLevel::High,
                ProviderReasoningEffortLevel::Xhigh,
            ]
        );
    }

    #[test]
    fn mcp_and_skill_filters_match_id_transport_scope_and_tags() {
        use crate::mcp::filter_mcp_servers;
        use crate::skills::filter_skills;
        use vibex_core::{
            McpServer, McpServerId, McpServerScopeKind, McpServerStatus, McpServerTransportKind,
            Skill, SkillId, SkillScopeKind, SkillSourceKind, SkillStatus,
        };

        let mcp = McpServer {
            id: McpServerId::parse("mcp_custom_1").expect("valid mcp id"),
            display_name: "Filesystem".into(),
            transport_kind: McpServerTransportKind::Http,
            status: McpServerStatus::Enabled,
            scope_kind: McpServerScopeKind::Workspace,
            project_id: None,
            workspace_id: None,
            command: None,
            args: Vec::new(),
            env: Vec::new(),
            url: None,
            headers: Vec::new(),
            description: None,
            tags: vec!["docs".into(), "market:fs".into()],
            secret_references: Vec::new(),
            provider_matrix: Vec::new(),
            agent_matrix: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };
        let mcps = vec![mcp];
        assert_eq!(filter_mcp_servers(&mcps, "mcp_custom_1").len(), 1);
        assert_eq!(filter_mcp_servers(&mcps, "http").len(), 1);
        assert_eq!(filter_mcp_servers(&mcps, "workspace").len(), 1);
        assert_eq!(filter_mcp_servers(&mcps, "docs").len(), 1);
        assert_eq!(filter_mcp_servers(&mcps, "nonexistent").len(), 0);

        let skill = Skill {
            id: SkillId::parse("skill_git_1").expect("valid skill id"),
            display_name: "Commit Helper".into(),
            source_kind: SkillSourceKind::Manual,
            status: SkillStatus::Enabled,
            scope_kind: SkillScopeKind::Global,
            project_id: None,
            workspace_id: None,
            source_uri: None,
            description: None,
            tags: vec!["vcs".into()],
            content_preview: None,
            body: None,
            provider_matrix: Vec::new(),
            agent_matrix: Vec::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
            deleted_at_ms: None,
        };
        let skills = vec![skill];
        assert_eq!(filter_skills(&skills, "skill_git_1").len(), 1);
        assert_eq!(filter_skills(&skills, "manual").len(), 1);
        assert_eq!(filter_skills(&skills, "global").len(), 1);
        assert_eq!(filter_skills(&skills, "vcs").len(), 1);
        assert_eq!(filter_skills(&skills, "missing").len(), 0);
    }

    #[test]
    fn config_center_stage_widths_preserve_reading_and_workbench_hierarchy() {
        assert_eq!(shared::WORKBENCH_STAGE_MAX_WIDTH, 1120.0);
        assert_eq!(shared::DETAIL_STAGE_MAX_WIDTH, 1120.0);
        assert_eq!(shared::PROVIDERS_STAGE_MAX_WIDTH, 1120.0);
        assert_eq!(shared::PROMPT_WRITING_STAGE_MAX_WIDTH, 900.0);
        // Writing canvas stays focused and narrower than the unified 1120px five-section stage
        const {
            assert!(shared::PROMPT_WRITING_STAGE_MAX_WIDTH < shared::DETAIL_STAGE_MAX_WIDTH);
            assert!(shared::DETAIL_STAGE_MAX_WIDTH == shared::WORKBENCH_STAGE_MAX_WIDTH);
            assert!(shared::WORKBENCH_STAGE_MAX_WIDTH == shared::PROVIDERS_STAGE_MAX_WIDTH);
        }
    }

    #[test]
    fn route_stage_geometry_protects_aspect_ratio_and_wire_span_across_viewports() {
        use crate::providers::route_stage_canvas::{
            ROUTE_STAGE_MAX_WIDTH, ROUTE_STAGE_MIN_HEIGHT, compute_route_stage_geometry,
        };

        // Narrow viewport: no column overlap, positive wire span, minimum height floor respected
        let narrow = compute_route_stage_geometry(360.0, 1, 1);
        assert_eq!(narrow.stage_w, 360.0);
        assert_eq!(narrow.origin_x, 0.0);
        assert!(narrow.wire_span >= 24.0, "wire span: {}", narrow.wire_span);
        assert!(narrow.agent_x + narrow.side_w < narrow.hub_x);
        assert!(narrow.hub_x + narrow.hub_w < narrow.lane_x);
        assert!(narrow.canvas_h >= ROUTE_STAGE_MIN_HEIGHT);

        // Standard desktop inside 1160px stage
        let desktop = compute_route_stage_geometry(1100.0, 2, 2);
        assert_eq!(desktop.stage_w, ROUTE_STAGE_MAX_WIDTH);
        assert!((desktop.origin_x - 70.0).abs() < 0.01);
        assert!(desktop.wire_span >= 64.0 && desktop.wire_span <= 160.0);
        let desktop_ratio = desktop.stage_w / desktop.canvas_h;
        assert!(
            desktop_ratio <= 4.5,
            "sparse route stage should keep readable aspect ratio, got {desktop_ratio}"
        );

        // Ultra-wide 2K/4K viewport: active graph remains clamped and centered, identical wire span
        let ultrawide = compute_route_stage_geometry(2560.0, 1, 1);
        assert_eq!(ultrawide.stage_w, ROUTE_STAGE_MAX_WIDTH);
        assert!((ultrawide.origin_x - (2560.0 - ROUTE_STAGE_MAX_WIDTH) * 0.5).abs() < 0.01);
        assert!((ultrawide.wire_span - desktop.wire_span).abs() < 0.01);

        // Dense lanes grow vertically up to the 360px cap
        let dense = compute_route_stage_geometry(1100.0, 2, 8);
        assert_eq!(dense.canvas_h, 360.0);
    }

    #[test]
    fn prompts_writing_canvas_and_unified_toolbar_contract_holds() {
        let prompts_src = include_str!("prompts/mod.rs");
        assert!(prompts_src.contains("PROMPT_WRITING_STAGE_MAX_WIDTH"));
        assert!(prompts_src.contains("centered_full_height_stage("));
        assert!(prompts_src.contains("workbench_breadcrumb_bar("));
        assert!(prompts_src.contains("let toolbar = view()"));
        assert!(
            !prompts_src.contains("border_r_1()"),
            "Prompts uses unified full-canvas overview → editor layout without split sidebars"
        );
        assert!(
            !prompts_src.contains("let footer = view()"),
            "Prompts actions must be unified in the top toolbar rather than a detached bottom footer"
        );
    }

    #[test]
    fn all_five_config_center_modules_share_unified_surface_architecture() {
        let nav_src = include_str!("nav.rs");
        let shared_src = include_str!("shared.rs");
        let agents_src = include_str!("agents/mod.rs");
        let mcp_src = include_str!("mcp/mod.rs");
        let mcp_market = include_str!("mcp/market.rs");
        let skills_src = include_str!("skills/mod.rs");
        let skills_market = include_str!("skills/market.rs");
        let providers_mod = include_str!("providers/mod.rs");
        let providers_sidebar = include_str!("providers/sidebar.rs");
        let providers_detail = include_str!("providers/provider_detail.rs");
        let providers_gateway = include_str!("providers/gateway.rs");
        let providers_route_group = include_str!("providers/route_group.rs");
        let providers_create = include_str!("providers/create.rs");
        let prompts_src = include_str!("prompts/mod.rs");

        // Top navigation bar matches Repo Hub's 52px pill-track chrome with English nav labels
        assert!(nav_src.contains("render_top_nav_bar"));
        assert!(nav_src.contains("theme.pill_track"));
        assert!(nav_src.contains("border_b_1()"));
        assert_eq!(i18n::nav_agents_label(NshLocale::ZhCn), "Agents");
        assert_eq!(i18n::nav_providers_label(NshLocale::ZhCn), "Provider");
        assert_eq!(i18n::nav_plugins_label(NshLocale::ZhCn), "Plugins");
        assert_eq!(i18n::nav_mcp_label(NshLocale::ZhCn), "MCP");
        assert_eq!(i18n::nav_skills_label(NshLocale::ZhCn), "Skills");
        assert_eq!(i18n::nav_prompts_label(NshLocale::ZhCn), "Prompt");

        // Shared card frame enforces strict flex shrink + clipping and aligned footer rail
        assert!(shared_src.contains("pub fn catalog_card_frame("));
        assert!(shared_src.contains("pub fn detail_identity_plate("));
        assert!(shared_src.contains(".overflow_hidden()"));
        assert!(shared_src.contains(".flex_shrink(1.0)"));

        // All five sections share the unified full-canvas overview header, toolbar dock,
        // 1120px stage width, and precision workbench cards (zero split-pane sidebars)
        for src in [
            agents_src,
            providers_sidebar,
            mcp_src,
            skills_src,
            prompts_src,
        ] {
            assert!(src.contains("WORKBENCH_STAGE_MAX_WIDTH"));
            assert!(src.contains("workbench_section_header("));
            assert!(src.contains("workbench_toolbar_dock("));
            assert!(src.contains("catalog_card_frame("));
            assert!(!src.contains("border_r_1()"));
        }
        for src in [mcp_market, skills_market] {
            assert!(src.contains("catalog_card_frame("));
            assert!(src.contains("detail_identity_plate("));
            assert!(src.contains("workbench_breadcrumb_bar("));
        }

        // All five detail/drill-in flows share the sticky breadcrumb header
        for src in [agents_src, providers_mod, mcp_src, skills_src, prompts_src] {
            assert!(src.contains("workbench_breadcrumb_bar("));
        }

        // Providers & Gateway keep hairline KPI strips and unified 1120px detail stages
        assert!(providers_gateway.contains("ws_kpi_strip("));
        assert!(providers_detail.contains("ws_kpi_strip("));
        assert!(providers_route_group.contains("ws_kpi_strip("));
        for src in [
            providers_detail,
            providers_gateway,
            providers_route_group,
            providers_create,
        ] {
            assert!(src.contains("PROVIDERS_STAGE_MAX_WIDTH"));
            assert!(src.contains("centered_stage("));
        }

        // Desktop system notification layer owns toast feedback; Config Center
        // renders neither a duplicate toast overlay nor static notice banners.
        let overlays_src = include_str!("overlays.rs");
        let agents_install = include_str!("agents/install.rs");
        assert!(!overlays_src.contains("pub fn render_top_toast("));
        assert!(!agents_src.contains("callout_banner("));
        assert!(!agents_install.contains("callout_banner("));
        assert!(!mcp_src.contains("validation_result_banner("));
        assert!(!skills_src.contains("validation_result_banner("));

        // Agent version controls integrate into the top identity plate with real runtime install progress
        assert!(agents_src.contains("detail_identity_plate_with_extras("));
        assert!(agents_install.contains("pub fn render_agent_install_actions("));
        assert!(agents_src.contains("present_agent_install_progress("));
        assert!(!agents_src.contains("compute_agent_install_progress("));

        // Skill catalog cards only show loading skeletons while summary fetch is pending
        assert!(skills_market.contains("market_summary_pending.contains("));

        // Full-card clickability: root workbench card handles on_press with cursor_pointer
        assert!(shared_src.contains(".cursor_pointer()\n        .on_press(on_open)"));

        // Create Provider gallery groups presets into horizontal compact multi-column sections
        assert!(providers_create.contains("PRESET_GALLERY_STAGE_MAX_WIDTH"));
        assert!(providers_create.contains("pub fn preset_gallery_columns("));
        assert!(providers_create.contains("pub fn compact_preset_host("));
    }

    #[test]
    fn provider_preset_gallery_columns_and_host_formatting_are_consistent() {
        use crate::providers::create::{compact_preset_host, preset_gallery_columns};

        assert_eq!(preset_gallery_columns(400.0), 1);
        assert_eq!(preset_gallery_columns(500.0), 2);
        assert_eq!(preset_gallery_columns(800.0), 3);
        assert_eq!(preset_gallery_columns(1060.0), 4);
        assert_eq!(preset_gallery_columns(1300.0), 5);
        assert_eq!(preset_gallery_columns(2200.0), 6);

        let preset = ProviderPresetView {
            id: "anthropic".into(),
            display_name: "Anthropic".into(),
            brand_identity: "anthropic".into(),
            category: PresetCategoryKind::Vendor,
            is_user_defined: false,
            no_key: false,
            plan_note: None,
            website: Some("https://www.anthropic.com/claude".into()),
            signup_url: None,
            wire_api: vibex_core::ProviderModelWireApi::AnthropicMessages,
            base_url: "https://api.anthropic.com/v1".into(),
            endpoints: Vec::new(),
            models_url: None,
            catalog_id: None,
            icon: None,
            models: vec![],
            default_model: None,
            regions: vec![],
        };
        assert_eq!(compact_preset_host(&preset), "www.anthropic.com");

        let mut fallback = preset;
        fallback.website = None;
        assert_eq!(compact_preset_host(&fallback), "api.anthropic.com");
    }

    #[test]
    fn agent_install_progress_reflects_real_runtime_state_without_fake_percentages() {
        use vibex_core::{
            AgentManagedInstallActivity, AgentManagedInstallProgress, AgentManagedInstallStage,
        };
        use vibex_nsh_ui::NshLocale;

        let started = 1_700_000_000_000_i64;

        // 1) Resolving release is indeterminate (never fabricates 8%)
        let resolving = AgentManagedInstallProgress {
            stage: AgentManagedInstallStage::ResolvingRelease,
            activity: Some(AgentManagedInstallActivity::ResolvingRelease),
            percent: None,
            downloaded_bytes: None,
            total_bytes: None,
            started_at_ms: started,
            updated_at_ms: started + 1_200,
        };
        let d0 = agents::present_agent_install_progress(
            Some(&resolving),
            "fallback",
            started + 1_500,
            NshLocale::En,
        );
        assert_eq!(d0.active_stage, 0);
        assert_eq!(d0.percent, None);
        assert_eq!(d0.primary_label, "Resolving");
        assert_eq!(d0.secondary_label, "1s");

        // 2) Downloading package with Content-Length shows exact percent, bytes, and real elapsed time
        let downloading = AgentManagedInstallProgress {
            stage: AgentManagedInstallStage::DownloadingPackage,
            activity: Some(AgentManagedInstallActivity::DownloadingPackage),
            percent: Some(42),
            downloaded_bytes: Some(21 * 1024 * 1024),
            total_bytes: Some(50 * 1024 * 1024),
            started_at_ms: started,
            updated_at_ms: started + 12_000,
        };
        let d1 = agents::present_agent_install_progress(
            Some(&downloading),
            "fallback",
            started + 15_000,
            NshLocale::ZhCn,
        );
        assert_eq!(d1.active_stage, 1);
        assert_eq!(d1.percent, Some(42));
        assert_eq!(d1.primary_label, "42%");
        assert_eq!(d1.secondary_label, "21.0 MB / 50.0 MB · 15s");

        // 3) Chunked download without Content-Length shows real downloaded bytes instead of fake %
        let chunked = AgentManagedInstallProgress {
            stage: AgentManagedInstallStage::DownloadingPackage,
            activity: Some(AgentManagedInstallActivity::DownloadingPackage),
            percent: None,
            downloaded_bytes: Some(8 * 1024 * 1024),
            total_bytes: None,
            started_at_ms: started,
            updated_at_ms: started + 8_000,
        };
        let d_chunked = agents::present_agent_install_progress(
            Some(&chunked),
            "fallback",
            started + 8_000,
            NshLocale::En,
        );
        assert_eq!(d_chunked.active_stage, 1);
        assert_eq!(d_chunked.percent, None);
        assert_eq!(d_chunked.primary_label, "8.0 MB");
        assert_eq!(d_chunked.secondary_label, "8s");

        // 4) Extracting & verifying with measured archive progress shows exact extraction percent
        let extracting = AgentManagedInstallProgress {
            stage: AgentManagedInstallStage::ExtractingAndVerifying,
            activity: Some(AgentManagedInstallActivity::ExtractingAndVerifying),
            percent: Some(75),
            downloaded_bytes: None,
            total_bytes: None,
            started_at_ms: started,
            updated_at_ms: started + 20_000,
        };
        let d2 = agents::present_agent_install_progress(
            Some(&extracting),
            "fallback",
            started + 20_000,
            NshLocale::En,
        );
        assert_eq!(d2.active_stage, 2);
        assert_eq!(d2.percent, Some(75));
        assert_eq!(d2.primary_label, "75%");
        assert_eq!(d2.secondary_label, "20s");

        // 5) Probing runtime stays indeterminate and formats elapsed time past 1 minute cleanly
        let probing = AgentManagedInstallProgress {
            stage: AgentManagedInstallStage::ProbingRuntime,
            activity: Some(AgentManagedInstallActivity::ProbingRuntime),
            percent: None,
            downloaded_bytes: None,
            total_bytes: None,
            started_at_ms: started,
            updated_at_ms: started + 65_000,
        };
        let d3 = agents::present_agent_install_progress(
            Some(&probing),
            "fallback",
            started + 65_000,
            NshLocale::En,
        );
        assert_eq!(d3.active_stage, 3);
        assert_eq!(d3.percent, None);
        assert_eq!(d3.primary_label, "Probing");
        assert_eq!(d3.secondary_label, "1m 05s");

        // Native animation-graph geometry: determinate fill translates cleanly without
        // distorting rounded caps, and indeterminate sweep loops seamlessly off-edge to off-edge.
        assert_eq!(agents::determinate_fill_translate_x(0, 600.0), -600.0);
        assert_eq!(agents::determinate_fill_translate_x(50, 600.0), -300.0);
        assert_eq!(agents::determinate_fill_translate_x(100, 600.0), 0.0);

        let seg_w = agents::indeterminate_bar_segment_width(600.0);
        assert!((seg_w - 160.0).abs() < 0.01);
        let spec = agents::indeterminate_bar_motion_spec(600.0);
        assert_eq!(
            spec.start_values().collect::<Vec<_>>(),
            vec![(nsh_core::animation::MotionChannel::TranslateX, -seg_w)]
        );
    }

    #[test]
    fn builtin_provider_presets_resolve_clean_brand_marks_without_false_agent_matches() {
        use vibex_nsh_ui::icons::resolve_model_brand_mark;

        let presets = vibex_core::provider_presets();
        assert!(!presets.is_empty());

        let mut missing: Vec<String> = Vec::new();
        for preset in &presets {
            let mut parts: Vec<&str> = Vec::new();
            for c in [
                preset.catalog_id.as_deref(),
                preset.icon.as_deref(),
                preset.source_provider_id.as_deref(),
                Some(preset.id.as_str()),
                Some(preset.display_name.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                let trimmed = c.trim();
                if !trimmed.is_empty() && !parts.contains(&trimmed) {
                    parts.push(trimmed);
                }
            }
            let identity = parts.join("|");
            match resolve_model_brand_mark(&identity) {
                Some(m) => {
                    if preset.id == "deepinfra" {
                        assert_eq!(m.path, "model-providers/deepinfra.svg");
                    }
                    if preset.id == "sambanova" {
                        assert_eq!(m.path, "model-providers/sambanova.svg");
                    }
                    if preset.id == "ollama" {
                        assert_eq!(m.path, "model-providers/ollama.svg");
                    }
                    if preset.id == "openrouter" {
                        assert_eq!(m.path, "model-providers/openrouter.svg");
                    }
                }
                None => missing.push(format!("{} ({identity})", preset.display_name)),
            }
        }

        assert!(
            missing.is_empty(),
            "built-in presets missing brand marks: {missing:?}"
        );

        // Unbranded custom names containing "pi" or "nova" must NOT falsely match agents.
        assert!(resolve_model_brand_mark("my-api-proxy").is_none());
        assert!(resolve_model_brand_mark("supernova-relay").is_none());
        assert!(resolve_model_brand_mark("any").is_none());
        assert!(resolve_model_brand_mark("ephone").is_none());
    }

    #[test]
    fn detail_header_agent_summary_and_mcp_skill_helpers_match_contract() {
        use crate::bridge::{
            AgentTargetInfo, extract_url_host, format_epoch_ms_date, format_mcp_market_env_summary,
            format_mcp_server_params_summary, format_skill_content_summary,
            skill_installed_repo_url, user_facing_tags,
        };
        use crate::shared::{DETAIL_FACT_AGENTS_MAX_VISIBLE, ordered_fact_agents};
        use vibex_core::{
            MarketEnvRequirement, McpServer, McpServerEnvEntry, McpServerHeaderEntry, McpServerId,
            McpServerScopeKind, McpServerStatus, McpServerTransportKind,
        };

        // Shared agent summary contract: max 8 visible logos, {extra}+ overflow,
        // never prints "所有已添加 Agent" / "All added agents".
        assert_eq!(DETAIL_FACT_AGENTS_MAX_VISIBLE, 8);
        let shared_src = include_str!("shared.rs");
        assert!(!shared_src.contains("所有已添加 Agent"));
        assert!(!shared_src.contains("All added agents"));
        assert!(shared_src.contains("format!(\"{extra}+\")"));

        let catalog: Vec<AgentTargetInfo> = (1..=10)
            .map(|i| AgentTargetInfo {
                id: format!("agent-{i:02}"),
                display_name: format!("Agent {i}"),
                brand_identity: format!("agent-{i:02}"),
                added: true,
            })
            .collect();
        let enabled = vec![
            "agent-05".to_string(),
            "agent-02".to_string(),
            "agent-05".to_string(),
            "custom-z".to_string(),
            "agent-01".to_string(),
        ];
        assert_eq!(
            ordered_fact_agents(&enabled, &catalog),
            vec!["agent-01", "agent-02", "agent-05", "custom-z"]
        );

        // MCP runtime mode labels describe local/remote transport cleanly.
        assert_eq!(
            i18n::mcp_runtime_mode_label(McpServerTransportKind::Http, NshLocale::ZhCn),
            "远程 HTTP"
        );
        assert_eq!(
            i18n::mcp_runtime_mode_label(McpServerTransportKind::Sse, NshLocale::ZhCn),
            "远程 SSE"
        );
        assert_eq!(
            i18n::mcp_runtime_mode_label(McpServerTransportKind::Stdio, NshLocale::ZhCn),
            "本地 Stdio"
        );
        assert_eq!(
            i18n::mcp_runtime_mode_label(McpServerTransportKind::Http, NshLocale::En),
            "Remote HTTP"
        );
        assert_eq!(
            i18n::mcp_runtime_mode_label(McpServerTransportKind::Stdio, NshLocale::En),
            "Local Stdio"
        );

        assert_eq!(
            i18n::mcp_package_kind_label("remote", NshLocale::ZhCn).as_deref(),
            Some("远程托管")
        );
        assert_eq!(
            i18n::mcp_package_kind_label("npm", NshLocale::ZhCn).as_deref(),
            Some("npm")
        );
        assert_eq!(
            i18n::mcp_package_kind_label("pypi", NshLocale::En).as_deref(),
            Some("PyPI")
        );

        // Date and URL host formatting.
        assert_eq!(format_epoch_ms_date(0), None);
        assert_eq!(format_epoch_ms_date(-100), None);
        assert_eq!(
            format_epoch_ms_date(1_700_000_000_000).as_deref(),
            Some("2023-11-14")
        );
        assert_eq!(
            format_epoch_ms_date(1_709_164_800_000).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(
            extract_url_host("https://colleague.ac/mcp"),
            Some("colleague.ac")
        );
        assert_eq!(
            extract_url_host("http://localhost:8080/sse"),
            Some("localhost:8080")
        );
        assert_eq!(extract_url_host("not-a-url"), None);

        // Market env & installed server parameter summaries.
        assert_eq!(
            format_mcp_market_env_summary(&[], NshLocale::ZhCn),
            "免配置"
        );
        assert_eq!(
            format_mcp_market_env_summary(
                &[MarketEnvRequirement {
                    name: "API_KEY".into(),
                    target: None,
                    description: None,
                    required: true,
                    secret: true,
                    default_value: None,
                    placeholder: None,
                }],
                NshLocale::ZhCn,
            ),
            "1 项必填 · 含密钥"
        );

        let server = McpServer {
            id: McpServerId::new(),
            display_name: "Demo".into(),
            transport_kind: McpServerTransportKind::Http,
            status: McpServerStatus::Enabled,
            scope_kind: McpServerScopeKind::Global,
            project_id: None,
            workspace_id: None,
            command: None,
            args: vec![],
            env: vec![McpServerEnvEntry {
                name: "TOKEN".into(),
                value: "x".into(),
            }],
            url: Some("https://api.example.com/mcp".into()),
            headers: vec![McpServerHeaderEntry {
                name: "X-Auth".into(),
                value: "y".into(),
            }],
            description: None,
            tags: vec!["market:demo/server".into(), "productivity".into()],
            secret_references: vec![],
            provider_matrix: vec![],
            agent_matrix: vec![],
            created_at_ms: 0,
            updated_at_ms: 1_709_164_800_000,
            deleted_at_ms: None,
        };
        assert_eq!(
            format_mcp_server_params_summary(&server, NshLocale::ZhCn),
            "1 环境变量 · 1 请求头"
        );
        assert_eq!(user_facing_tags(&server.tags), vec!["productivity"]);

        // Skill content and repository URL helpers.
        assert_eq!(format_skill_content_summary("   ", NshLocale::ZhCn), None);
        assert!(
            format_skill_content_summary("# Heading\nline 2\nline 3", NshLocale::ZhCn)
                .as_deref()
                .is_some_and(|s| s.ends_with("3 行"))
        );
        assert_eq!(
            skill_installed_repo_url(Some("market:acme/skills/deploy")).as_deref(),
            Some("https://github.com/acme/skills")
        );
        assert_eq!(
            skill_installed_repo_url(Some("https://example.com/repo")).as_deref(),
            Some("https://example.com/repo")
        );
        assert_eq!(skill_installed_repo_url(Some("/local/path")), None);
    }

    #[test]
    fn provider_and_route_group_card_metadata_helpers_format_cleanly() {
        use crate::providers::sidebar::{
            format_provider_card_subtitle, provider_primary_model_preview,
            route_member_preview_labels,
        };
        use crate::shared::CARD_AGENT_CLUSTER_MAX_VISIBLE;
        use vibex_core::{ProviderModelWireApi, RouteStrategy};

        assert_eq!(CARD_AGENT_CLUSTER_MAX_VISIBLE, 8);

        let provider = ProviderSidebarItem {
            id: "p1".into(),
            display_name: "any".into(),
            brand_identity: "any".into(),
            enabled: true,
            favorite: false,
            needs_key: false,
            has_enabled_model: true,
            route_groups_only: false,
            updated_at_ms: 0,
            health_tone: ProviderHealthTone::Unknown,
            health_label: String::new(),
            endpoint_url: "https://anyrouter.top/v1".into(),
            wire_api: Some(ProviderModelWireApi::AnthropicMessages),
            primary_model: Some("claude-sonnet-4-5".into()),
            model_ids: vec![
                "claude-sonnet-4-5".into(),
                "claude-opus-4-6".into(),
                "claude-haiku-4-5".into(),
            ],
            key_names: vec!["Primary".into()],
            bound_agent_ids: vec!["claude".into()],
        };
        assert_eq!(
            format_provider_card_subtitle(&provider),
            "anyrouter.top · Anthropic"
        );
        assert_eq!(
            provider_primary_model_preview(&provider),
            Some(("claude-sonnet-4-5", 2))
        );

        // Distinct providers collapse to crisp provider chain names.
        let distinct = vec![
            RouteGroupSidebarMember {
                provider_name: "any".into(),
                model_id: "deepseek-chat".into(),
                enabled: true,
            },
            RouteGroupSidebarMember {
                provider_name: "free".into(),
                model_id: "deepseek-chat".into(),
                enabled: true,
            },
            RouteGroupSidebarMember {
                provider_name: "backup".into(),
                model_id: "deepseek-reasoner".into(),
                enabled: false,
            },
        ];
        assert_eq!(
            route_member_preview_labels(&distinct),
            (vec![("any".into(), true), ("free".into(), true)], 1)
        );

        // Same provider keeps provider/model to distinguish members.
        let same_provider = vec![
            RouteGroupSidebarMember {
                provider_name: "any".into(),
                model_id: "deepseek-chat".into(),
                enabled: true,
            },
            RouteGroupSidebarMember {
                provider_name: "any".into(),
                model_id: "deepseek-reasoner".into(),
                enabled: false,
            },
        ];
        assert_eq!(
            route_member_preview_labels(&same_provider),
            (
                vec![
                    ("any / deepseek-chat".into(), true),
                    ("any / deepseek-reasoner".into(), false),
                ],
                0
            )
        );

        // Single member shows provider / model directly.
        assert_eq!(
            route_member_preview_labels(&distinct[..1]),
            (vec![("any / deepseek-chat".into(), true)], 0)
        );

        // Route group search and subtitle formatting.
        let route = RouteGroupSidebarItem {
            id: "rg-1".into(),
            display_name: "deepseek".into(),
            enabled: true,
            hidden: false,
            strategy: RouteStrategy::Ordered,
            agent_model_id: Some("deepseek-v3".into()),
            enabled_member_count: 2,
            total_member_count: 3,
            rule_count: 1,
            members: distinct,
            bound_agent_ids: vec![],
        };
        assert_eq!(
            crate::providers::sidebar::format_route_card_subtitle(&route, NshLocale::ZhCn),
            "deepseek-v3 · 按顺序 · 2/3 成员 · 1 条规则"
        );
        assert!(route_group_matches_search(&route, "deepseek-v3"));
        assert!(route_group_matches_search(&route, "backup"));
        assert!(route_group_matches_search(&route, "reasoner"));
        assert!(!route_group_matches_search(&route, "gpt-5"));

        // Overview cards must stay clean without horizontal divider bars or
        // high-alpha border overrides on low-alpha border tokens.
        let shared_src = include_str!("shared.rs");
        let sidebar_src = include_str!("providers/sidebar.rs");
        assert!(!shared_src.contains("with_alpha(theme.divider_border"));
        assert!(!sidebar_src.contains("with_alpha(theme.tile_border"));
    }

    #[test]
    fn sidebar_enter_reveal_parks_offscreen_and_skips_internal_tab_switches() {
        let root_src = include_str!("lib.rs")
            .split_once("#[cfg(test)]")
            .map(|(prod, _)| prod)
            .expect("lib.rs has tests");
        assert!(
            root_src.contains("card_reveal.park()"),
            "hidden Config Center surfaces must park reveal slots off-screen to avoid re-entry flashes"
        );
        assert!(
            !root_src.contains("section_changed"),
            "switching tabs inside Config Center must not replay the sidebar entrance reveal"
        );
        assert!(
            root_src.contains("page_chrome_fade_motion_spec()"),
            "Config Center top navigation bar should use an anchored fade without vertical jump"
        );
    }

    #[test]
    fn plugins_grouping_risk_tiering_and_external_link_guard() {
        use vibex_core::{
            InstalledPlugin, PLUGIN_MANIFEST_SCHEMA_VERSION, PluginAutoUpdatePolicy,
            PluginCapabilities, PluginCategory, PluginContributes, PluginId, PluginLifecycleState,
            PluginManifest, PluginSourceKind, PluginTrustTier,
        };

        let make_plugin = |slug: &str, state: PluginLifecycleState| -> InstalledPlugin {
            let id = PluginId::parse(format!("acme.{slug}")).unwrap();
            let manifest = PluginManifest {
                schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
                api_version: None,
                id: id.clone(),
                slug: slug.to_owned(),
                name: slug.to_owned(),
                name_locales: std::collections::BTreeMap::new(),
                version: "1.0.0".to_owned(),
                min_vibex_version: "0.2.0".to_owned(),
                nsh_runtime_version: None,
                publisher: "acme".to_owned(),
                license: "MIT".to_owned(),
                description: "test".to_owned(),
                description_locales: std::collections::BTreeMap::new(),
                readme_locales: std::collections::BTreeMap::new(),
                screenshots: Vec::new(),
                category: PluginCategory::Theme,
                tags: vec![],
                icon: None,
                icon_light: None,
                icon_dark: None,
                homepage: None,
                repository: None,
                contributes: PluginContributes::default(),
                capabilities: PluginCapabilities::default(),
            };
            InstalledPlugin {
                plugin_id: id,
                slug: slug.to_owned(),
                display_name: slug.to_owned(),
                source_kind: PluginSourceKind::Marketplace,
                trust_tier: PluginTrustTier::Verified,
                category: PluginCategory::Theme,
                lifecycle_state: state,
                installed_version: "1.0.0".to_owned(),
                pinned_version: None,
                auto_update_policy: PluginAutoUpdatePolicy::Default,
                expose_tools_to_agents: false,
                idle_keep_forever: false,
                source_uri: None,
                created_by_session_id: None,
                active_content_sha256: "a".repeat(64),
                manifest,
                last_used_at_ms: None,
                last_error_code: None,
                last_error_message: None,
                installed_at_ms: 1,
                updated_at_ms: 1,
            }
        };

        let p_on = make_plugin("one", PluginLifecycleState::Enabled);
        let p_off = make_plugin("two", PluginLifecycleState::Disabled);
        let mixed = [&p_on, &p_off];
        let (active, off) = group_installed_plugins(&mixed);
        assert_eq!(active.len(), 1);
        assert_eq!(off.len(), 1);

        // When every filtered plugin is disabled, keep them directly visible.
        let only_off = [&p_off];
        let (active_only_off, folded) = group_installed_plugins(&only_off);
        assert_eq!(active_only_off.len(), 1);
        assert!(folded.is_empty());

        // Permission risk tiering.
        assert_eq!(
            classify_plugin_permission_tier("workspace.read"),
            PluginPermissionRiskTier::Read
        );
        assert_eq!(
            classify_plugin_permission_tier("workspace.write"),
            PluginPermissionRiskTier::Modify
        );
        assert_eq!(
            classify_plugin_permission_tier("network.http:api.github.com"),
            PluginPermissionRiskTier::Operate
        );

        // External URL phishing guard.
        assert_eq!(
            parse_safe_external_link_host("https://github.com/vibex-ai/vibex-plugins").as_deref(),
            Some("github.com")
        );
        assert!(parse_safe_external_link_host("http://github.com/a/b").is_none());
        assert!(parse_safe_external_link_host("https://trusted.com@evil.example/path").is_none());

        // Localization labels & nav presence.
        assert_eq!(i18n::nav_plugins_label(NshLocale::En), "Plugins");
        assert_eq!(i18n::nav_plugins_label(NshLocale::ZhCn), "Plugins");
        assert_eq!(i18n::nav_plugins_label(NshLocale::ZhTw), "Plugins");
        assert_eq!(i18n::plugins_section_title(NshLocale::ZhCn), "插件");
        assert_eq!(
            nav::section_title(ManagementSection::Plugins, NshLocale::ZhCn),
            "Plugins"
        );

        // Plugin marketplace hides GitHub star counts (keeps downloads only) and wires user favorites.
        let plugins_mod = include_str!("plugins/mod.rs");
        let plugins_detail = include_str!("plugins/detail.rs");
        let plugins_publish = include_str!("plugins/publish.rs");
        assert!(!plugins_mod.contains("entry.stars"));
        assert!(!plugins_detail.contains("m.entry.stars"));
        assert!(!plugins_publish.contains("item.stars"));
        assert!(plugins_mod.contains("ManagementCommand::TogglePluginFavorite"));
        assert!(plugins_detail.contains("ManagementCommand::TogglePluginFavorite"));
        assert!(plugins_mod.contains("market_favorites_only"));
        assert!(plugins_mod.contains("installed_favorites_only"));
        assert!(plugins_mod.contains("resolve_plugin_icon_uri"));
        assert!(plugins_detail.contains("resolve_plugin_icon_uri"));

        // Plugin private/management surfaces wire loading states for async actions.
        assert!(plugins_publish.contains("published_loading"));
        assert!(plugins_publish.contains("ManagementCommand::RefreshPublishedPlugins"));
        assert!(plugins_publish.contains("is_plugin_action_busy(plugins, &pid, \"visibility\")"));
        assert!(plugins_publish.contains("is_plugin_action_busy(plugins, &pid, \"withdraw\")"));
        assert!(plugins_publish.contains("a.polling"));
        assert!(plugins_publish.contains("m.checking"));
        assert!(plugins_mod.contains("plugins.loading && plugins.installed.is_empty()"));
        assert!(plugins_mod.contains("loading_accent_cta_btn"));
        assert!(plugins_detail.contains("oauth_disconnect"));
        assert!(plugins_detail.contains("save_settings"));
        assert!(plugins_detail.contains("save_secret"));
        assert!(plugins_detail.contains("webhook_test"));
    }

    #[test]
    fn management_bridge_shares_arc_snapshots_zero_copy() {
        let initial = Arc::new(ManagementSnapshot {
            revision: 1,
            active_section: ManagementSection::Agents,
            ..Default::default()
        });
        let (bridge, mut cmd_rx) = ManagementBridge::new(Arc::clone(&initial));
        let mut rx_a = bridge.subscribe_snapshots();
        let mut rx_b = bridge.subscribe_snapshots();

        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &initial));

        let next = Arc::new(ManagementSnapshot {
            revision: 2,
            active_section: ManagementSection::Providers,
            ..Default::default()
        });
        bridge.push_snapshot(Arc::clone(&next));

        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &next));
        assert!(Arc::ptr_eq(&rx_a.try_recv().expect("rx_a"), &next));
        assert!(Arc::ptr_eq(&rx_b.try_recv().expect("rx_b"), &next));

        let duplicate = Arc::new(ManagementSnapshot {
            revision: 2,
            active_section: ManagementSection::Providers,
            ..Default::default()
        });
        assert!(!bridge.push_snapshot_if_changed(duplicate));
        assert!(Arc::ptr_eq(&bridge.latest_snapshot(), &next));
        assert!(rx_a.try_recv().is_err());

        bridge.send(ManagementCommand::SelectSection {
            section: ManagementSection::Mcp,
            discard_dirty: false,
        });
        assert!(matches!(
            cmd_rx.try_recv().ok(),
            Some(ManagementCommand::SelectSection {
                section: ManagementSection::Mcp,
                discard_dirty: false,
            })
        ));
    }
}
