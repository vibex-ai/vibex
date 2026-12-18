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
pub mod prompts;
pub mod shared;
pub mod skills;

use nsh_core::prelude::*;
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{NshTheme, apply_ui_font, begin_page_render, use_bridge_snapshot};

pub use bridge::{
    AgentAuthBrowserHandoffView, AgentAuthEnvVarView, AgentAuthMethodView, AgentAuthStatusTone,
    AgentAuthTerminalStatus, AgentAuthTerminalView, AgentAuthView, AgentBuiltinToolAction,
    AgentBuiltinToolState, AgentDefaultSourceView, AgentInstallView, AgentProviderProfileItem,
    AgentRouteGroupItem, AgentSidebarItem, AgentTargetInfo, AgentsSlice, CustomAgentSubmit,
    MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot, McpEditorDraftInit,
    McpEditorSubmit, McpSlice, NavSummarySlice, PromptEditorDraftInit, PromptsSlice,
    SKILL_BUNDLE_VISIBLE_ROWS, SelectedAgentDetailView, SkillEditorDraftInit, SkillEditorSubmit,
    SkillsSlice, agent_matches_search, market_page_slice, market_timestamp_date,
    mcp_market_command_preview, mcp_server_endpoint_summary, normalized_prompt_draft,
    parse_mcp_args_lines, parse_mcp_env_lines, parse_mcp_header_lines, prompt_body_preview,
    prompt_draft_differs_from, reorder_ids_by_step, resource_market_icon_url,
    skill_market_repo_url, skill_market_search_query,
};

use crate::{
    agents::AgentsLocalState,
    mcp::McpLocalState,
    nav::{
        COMPACT_LAYOUT_MAX_WIDTH, NAV_RAIL_WIDE_MIN_WIDTH, render_compact_top_nav, render_nav_rail,
    },
    overlays::{ConfirmModalState, render_confirm_modal},
    prompts::PromptsLocalState,
    skills::SkillsLocalState,
};

/// Root NSH component for the Vibex Config Center.
pub struct ManagementRoot;

impl Component for ManagementRoot {
    type Props = ();
    type Event = NoEvent;

    fn view(_props: (), _scope: Scope<NoEvent>) -> impl IntoElement {
        let (bridge, snap_sig) = use_bridge_snapshot::<ManagementSnapshot, ManagementCommand>();
        let agents_local = AgentsLocalState::init();
        let mcp_local = McpLocalState::init();
        let skills_local = SkillsLocalState::init();
        let prompts_local = PromptsLocalState::init();
        let confirm_modal: Signal<Option<ConfirmModalState>> = signal(None);
        let root_width: Signal<f32> = signal(1280.0);

        let b_main = bridge.clone();
        let b_modal = bridge;

        let shell = dynamic(move || {
            let snap = snap_sig.get();
            let width = root_width.get();
            let section_scope = match snap.active_section {
                ManagementSection::Agents => 1,
                ManagementSection::Providers => 2,
                ManagementSection::Mcp => 3,
                ManagementSection::Skills => 4,
                ManagementSection::PromptsHooks => 5,
                _ => 6,
            };
            begin_page_render(section_scope, false);
            agents_local.sync_from_snapshot(&snap);
            mcp_local.sync_from_snapshot(&snap);
            skills_local.sync_from_snapshot(&snap);
            prompts_local.sync_from_snapshot(&snap);

            let theme = NshTheme::from_palette(snap.theme);
            let compact_stacked = width < COMPACT_LAYOUT_MAX_WIDTH;
            let icon_rail_only = !compact_stacked && width < NAV_RAIL_WIDE_MIN_WIDTH;
            let master_width = if icon_rail_only { 272.0 } else { 296.0 };

            let (master_view, detail_view) = match snap.active_section {
                ManagementSection::Agents => (
                    agents::render_agents_sidebar(
                        snap.clone(),
                        agents_local,
                        theme,
                        b_main.clone(),
                    ),
                    agents::render_agents_detail(
                        snap.clone(),
                        agents_local,
                        confirm_modal,
                        theme,
                        b_main.clone(),
                    ),
                ),
                ManagementSection::Mcp => (
                    mcp::render_mcp_sidebar(snap.clone(), mcp_local, theme, b_main.clone()),
                    mcp::render_mcp_detail(
                        snap.clone(),
                        mcp_local,
                        confirm_modal,
                        theme,
                        b_main.clone(),
                    ),
                ),
                ManagementSection::Skills => (
                    skills::render_skills_sidebar(
                        snap.clone(),
                        skills_local,
                        theme,
                        b_main.clone(),
                    ),
                    skills::render_skills_detail(
                        snap.clone(),
                        skills_local,
                        confirm_modal,
                        theme,
                        b_main.clone(),
                    ),
                ),
                ManagementSection::PromptsHooks => (
                    prompts::render_prompts_sidebar(
                        snap.clone(),
                        prompts_local,
                        theme,
                        b_main.clone(),
                    ),
                    prompts::render_prompts_detail(
                        snap.clone(),
                        prompts_local,
                        confirm_modal,
                        theme,
                        b_main.clone(),
                    ),
                ),
                _ => (
                    view().size(px(0.0)).into_element(),
                    view().size(px(0.0)).into_element(),
                ),
            };

            let body = if compact_stacked {
                view()
                    .size_full()
                    .flex_col()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .child(render_compact_top_nav(
                        &snap,
                        prompts_local.dirty,
                        confirm_modal,
                        theme,
                        b_main.clone(),
                    ))
                    .child(
                        view()
                            .w_full()
                            .h(px(230.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(master_view),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .bg(theme.canvas_bg)
                            .overflow_hidden()
                            .child(detail_view),
                    )
            } else {
                view()
                    .size_full()
                    .flex_row()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .child(render_nav_rail(
                        &snap,
                        icon_rail_only,
                        prompts_local.dirty,
                        confirm_modal,
                        theme,
                        b_main.clone(),
                    ))
                    .child(
                        view()
                            .w(px(master_width))
                            .h_full()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(master_view),
                    )
                    .child(
                        view()
                            .flex_1()
                            .h_full()
                            .min_w(px(0.0))
                            .bg(theme.canvas_bg)
                            .overflow_hidden()
                            .child(detail_view),
                    )
            };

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
                &snap.appearance,
            );

            container.into_element()
        });

        let modal_layer = dynamic(move || {
            let snap = snap_sig.get();
            let theme = NshTheme::from_palette(snap.theme);
            render_confirm_modal(confirm_modal, snap.locale, theme, b_modal.clone())
        });

        view()
            .size_full()
            .relative()
            .child(shell)
            .child(modal_layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        McpMarketEntry, McpServerTransportKind, Prompt, PromptId, PromptKind, PromptScopeKind,
        PromptStatus, SkillMarketEntry,
    };
    use vibex_nsh_ui::NshLocale;

    #[test]
    fn borderless_tonal_design_forbids_all_border_calls() {
        let forbidden = [
            ".border(",
            ".border_1(",
            ".border_2(",
            ".border_t(",
            ".border_b(",
            ".border_l(",
            ".border_r(",
            ".border_color(",
        ];
        let sources: &[(&str, &str)] = &[
            ("lib.rs", include_str!("lib.rs")),
            ("nav.rs", include_str!("nav.rs")),
            ("overlays.rs", include_str!("overlays.rs")),
            ("shared.rs", include_str!("shared.rs")),
            ("agents/mod.rs", include_str!("agents/mod.rs")),
            ("agents/install.rs", include_str!("agents/install.rs")),
            ("agents/auth.rs", include_str!("agents/auth.rs")),
            ("agents/sources.rs", include_str!("agents/sources.rs")),
            (
                "agents/custom_agent.rs",
                include_str!("agents/custom_agent.rs"),
            ),
            ("mcp/mod.rs", include_str!("mcp/mod.rs")),
            ("mcp/editor.rs", include_str!("mcp/editor.rs")),
            ("mcp/market.rs", include_str!("mcp/market.rs")),
            ("skills/mod.rs", include_str!("skills/mod.rs")),
            ("skills/editor.rs", include_str!("skills/editor.rs")),
            ("skills/market.rs", include_str!("skills/market.rs")),
            ("prompts/mod.rs", include_str!("prompts/mod.rs")),
        ];
        for (name, source) in sources {
            let prod_src = source.split("#[cfg(test)]").next().unwrap_or(source);
            for pat in forbidden {
                assert!(
                    !prod_src.contains(pat),
                    "vibex-management-ui module `{name}` violates borderless tonal design: found `{pat}`"
                );
            }
        }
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
            install_status: vibex_core::AgentInstallStatus::Installed,
            managed_status: vibex_core::AgentManagedInstallStatus::Installed,
            status_label: "Enabled".into(),
            supports_model_providers: true,
            provider_profile_count: 2,
            show_install_prompt: false,
            pending: false,
            tools: vec![],
        };
        assert!(agent_matches_search(&item, ""));
        assert!(agent_matches_search(&item, "claude"));
        assert!(agent_matches_search(&item, "anthropic"));
        assert!(!agent_matches_search(&item, "codex"));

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
}
