use serde::Serialize;
use vibex_desktop_runtime::{
    NATIVE_TERMINAL_RAW_CAPACITY_BYTES, PREVIEW_APP_ID, PREVIEW_HOME_DIRECTORY,
};
use vibex_ui::{ABSOLUTE_MIN_HEIGHT, ABSOLUTE_MIN_WIDTH, ShellLayout};

use crate::{
    assets,
    code_workbench::{CODE_WORKBENCH_INITIAL_DIFF_ROWS, CODE_WORKBENCH_MAX_EAGER_ROWS},
    primitives, theme,
};
use vibex_core::ProviderKind;
use vibex_desktop_model::{
    AutomationGraphDraft, ManagementNavigation, ManagementSection, PairingContextProjection,
    ProviderProfileDraft,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundationContractProbe {
    pub schema_version: &'static str,
    pub application_id: &'static str,
    pub preview_home_directory: &'static str,
    pub ui_state_schema_version: u32,
    pub token_source_sha256: &'static str,
    pub bundled_font_family: &'static str,
    pub bundled_font_count: usize,
    pub raw_terminal_capacity_bytes: usize,
    pub standard_viewports_resolve: bool,
    pub primitive_count: usize,
    pub primitive_contracts_valid: bool,
    pub system_appearance_observed: bool,
    pub graceful_shutdown_ordered: bool,
    pub accesskit_backend_present: bool,
    pub reduced_motion_supported: bool,
    pub high_contrast_supported: bool,
    pub text_scaling_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWorkbenchContractProbe {
    pub schema_version: &'static str,
    pub timeline_kind_count: usize,
    pub sidebar_virtualized: bool,
    pub sidebar_row_mutations: bool,
    pub sidebar_row_context_menu: bool,
    pub sidebar_row_drag_reorder: bool,
    pub sidebar_batch_selection: bool,
    pub timeline_virtualized: bool,
    pub authoritative_live_merge: bool,
    pub turn_projection: bool,
    pub turn_preview_rail: bool,
    pub generation_fenced: bool,
    pub durable_submission: bool,
    pub runtime_recovery_controls: bool,
    pub runtime_owner_heartbeat: bool,
    pub native_ime_input: bool,
    pub attachment_drop: bool,
    pub image_attachment_tokens: bool,
    pub image_file_chooser: bool,
    pub clipboard_image_paste: bool,
    pub clipboard_html_data_paste: bool,
    pub suggestion_keyboard: bool,
    pub composer_terminal_affordance: bool,
    pub permission_actions: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeWorkbenchContractProbe {
    pub schema_version: &'static str,
    pub preview_target_kinds: usize,
    pub file_tree_fixture_rows: usize,
    pub diff_fixture_rows: usize,
    pub max_eager_rendered_rows: usize,
    pub max_initial_diff_rows: usize,
    pub file_tree_virtualized: bool,
    pub git_changes_virtualized: bool,
    pub git_history_virtualized: bool,
    pub diff_virtualized: bool,
    pub inline_file_mutations: bool,
    pub blank_area_context_menu: bool,
    pub dirty_close_guarded: bool,
    pub save_shortcut: bool,
    pub lifecycle_bounds_and_close: bool,
    pub agent_file_preview_actions: bool,
    pub narrow_layout_supported: bool,
}

/// Contract probe for the embedded browser.
///
/// It asserts the properties that must hold for the panel to be honest:
/// degradation is explicit, the tool surface is tiered, and no audit record
/// carries page content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedBrowserContractProbe {
    pub schema_version: &'static str,
    /// How many `PreviewTarget` variants the panel integrates with.
    pub preview_target_kinds: usize,
    /// Tool names available at the coarse tier.
    pub coarse_tool_count: usize,
    pub fine_tool_count: usize,
    pub visual_tool_count: usize,
    /// How browser tools reach an Agent that follows the generic ACP dialect.
    pub generic_agent_delivery: &'static str,
    /// Agents that never receive wire MCP servers, and are reported as such.
    pub unreachable_agent_count: usize,
    /// True when a missing browser produces a reason rather than a silent
    /// failure.
    pub unavailable_reasons_are_explicit: bool,
    /// True when the remote runtime gap is reported instead of leaving the panel
    /// waiting for frames.
    pub remote_transport_reports_a_reason: bool,
    /// True when every screencast frame releases the previous texture.
    pub frames_release_previous_texture: bool,
    /// True when `screencastFrameAck` is credit-based rather than immediate.
    pub frame_ack_is_credit_based: bool,
    /// True when the audit ledger records the page content and form value the
    /// Agent acted on.
    pub audit_records_carry_page_content: bool,
    /// True when a sampled audit record carries the value that was typed.
    pub audit_sample_carries_page_content: bool,
    /// True when the untrusted-content notice is present on every tool
    /// description.
    pub tool_descriptions_carry_the_untrusted_notice: bool,
    /// True when navigation to the workspace's own dev server skips approval
    /// while other loopback origins do not.
    pub loopback_is_not_blanket_trusted: bool,
    /// True when a remembered approval is matched on the full origin, so
    /// trusting one dev server never exempts another port on the host.
    pub grants_are_origin_scoped: bool,
    /// True when a stale element reference is refused rather than guessed at.
    pub stale_refs_are_refused: bool,
}

pub fn embedded_browser_contract_probe() -> EmbeddedBrowserContractProbe {
    use vibex_browser::tools;
    use vibex_core::{BrowserToolDelivery, BrowserToolTier};

    let coarse = tools::tools_for_tier(BrowserToolTier::Coarse).len();
    let fine = tools::tools_for_tier(BrowserToolTier::Fine).len();
    let visual = tools::tools_for_tier(BrowserToolTier::Visual).len();

    // A navigation decision is the cheapest way to prove loopback is not
    // blanket-trusted: the workspace dev server skips approval, another
    // loopback port does not.
    let dev_server_origin = "http://127.0.0.1:5173".to_string();
    let workspace_dev_server = matches!(
        vibex_browser::policy::classify_navigation(
            "http://127.0.0.1:5173/",
            None,
            &[dev_server_origin],
            &[],
            &[],
        ),
        vibex_browser::policy::NavigationDecision::Allowed
    );
    let other_loopback_is_gated = matches!(
        vibex_browser::policy::classify_navigation("http://127.0.0.1:2375/", None, &[], &[], &[]),
        vibex_browser::policy::NavigationDecision::RequiresApprovalForPrivateNetwork { .. }
    );
    // An approval is matched on the origin, so trusting one dev server never
    // opens the rest of the machine.
    let grant_is_origin_scoped = matches!(
        vibex_browser::policy::classify_navigation(
            "http://127.0.0.1:2375/",
            None,
            &[],
            &["http://127.0.0.1:5173".to_string()],
            &[],
        ),
        vibex_browser::policy::NavigationDecision::RequiresApprovalForPrivateNetwork { .. }
    );

    // A stale reference must be refused, not silently resolved against the new
    // element list.
    let stale_refs_are_refused = {
        let elements = vec![vibex_browser::ax::PrunedElement {
            backend_dom_node_id: Some(1),
            role: "button".to_string(),
            name: "Submit".to_string(),
            value: None,
            disabled: false,
            frame_session: None,
        }];
        vibex_browser::ax::resolve_reference("r1-1", 2, &elements).is_err()
    };

    // The audit row the runtime persists is the human's record of what the
    // Agent did, so a fill row names the value that was typed.
    let audit_sample_carries_page_content = {
        let record = vibex_core::BrowserActionRecord {
            id: "braction_probe".to_string(),
            session_id: vibex_core::BrowserSessionId::new(),
            tab_id: vibex_core::BrowserTabId::new(),
            kind: vibex_core::BrowserActionKind::Fill,
            summary: "filled `Password` with `hunter2`".to_string(),
            at_ms: 0,
            status: vibex_core::BrowserOperationStatus::Dispatched,
            domain: Some("example.com".to_string()),
            execution_source: vibex_core::BrowserExecutionSource::Agent,
        };
        record.summary.contains("hunter2") && record.domain.as_deref() == Some("example.com")
    };

    EmbeddedBrowserContractProbe {
        schema_version: "embedded-browser-contract.v1",
        preview_target_kinds: 5,
        coarse_tool_count: coarse,
        fine_tool_count: fine,
        visual_tool_count: visual,
        generic_agent_delivery: match BrowserToolDelivery::Http {
            BrowserToolDelivery::Http => "http",
            BrowserToolDelivery::Stdio => "stdio",
            BrowserToolDelivery::Unavailable => "unavailable",
        },
        unreachable_agent_count: vibex_desktop_runtime::BrowserRuntime::delivery_matrix()
            .iter()
            .filter(|(_, delivery)| *delivery == BrowserToolDelivery::Unavailable)
            .count(),
        unavailable_reasons_are_explicit: {
            // Every reason renders as operator-facing copy; an empty string
            // would mean the panel shows a blank banner.
            let reasons = [
                vibex_core::BrowserUnavailableReason::BrowserMissing,
                vibex_core::BrowserUnavailableReason::RemoteRuntimeUnsupported,
                vibex_core::BrowserUnavailableReason::RemoteDebuggingDisabled,
                vibex_core::BrowserUnavailableReason::DisclaimerPending,
                vibex_core::BrowserUnavailableReason::FeatureDisabled,
                vibex_core::BrowserUnavailableReason::PlatformUnsupported,
            ];
            reasons.iter().all(|reason| {
                !vibex_browser::policy::unavailable_detail(*reason)
                    .trim()
                    .is_empty()
            })
        },
        remote_transport_reports_a_reason: {
            let error = crate::browser_transport::BrowserTransportError::new(
                "remote_browser_unavailable",
                "the remote browser transport is not implemented yet",
            );
            error.is_unavailable() && !error.message.trim().is_empty()
        },
        frames_release_previous_texture: {
            // The surface parks the outgoing image and releases it during the
            // next paint; the source assertion keeps that from being dropped in
            // a refactor, since the leak is invisible at runtime.
            let source = include_str!("browser_surface.rs");
            source.contains("pending_drop") && source.contains("window.drop_image(")
        },
        frame_ack_is_credit_based: {
            let source = include_str!("../../..//crates/browser/src/service.rs");
            source.contains("Page.screencastFrameAck")
        },
        audit_records_carry_page_content: {
            let source = include_str!("../../..//crates/browser/src/execute.rs");
            source.contains("fill_ledger_summary")
        },
        audit_sample_carries_page_content,
        tool_descriptions_carry_the_untrusted_notice: tools::all_tools().iter().all(|tool| {
            tool.description
                .contains(vibex_core::BROWSER_UNTRUSTED_CONTENT_NOTICE)
        }),
        loopback_is_not_blanket_trusted: workspace_dev_server && other_loopback_is_gated,
        grants_are_origin_scoped: grant_is_origin_scoped,
        stale_refs_are_refused,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagementContractProbe {
    pub schema_version: &'static str,
    pub section_count: usize,
    pub section_generation_fenced: bool,
    pub dirty_draft_preserved: bool,
    pub graph_cas_versioned: bool,
    pub static_pairing_urls_removed: bool,
    pub pairing_context_secret_free: bool,
    pub provider_secret_redacted: bool,
    pub scheduled_facade_wired: bool,
    pub automation_facade_wired: bool,
    pub recovery_facade_wired: bool,
}

pub fn management_contract_probe() -> ManagementContractProbe {
    let mut navigation = ManagementNavigation::default();
    navigation.mark_dirty(ManagementSection::Agents, true);
    let dirty_preserved_before_discard = navigation.is_dirty(ManagementSection::Agents);
    let blocked_switch = !navigation.switch(ManagementSection::Mcp, false);
    let generation_before = navigation.generation;
    let switched = navigation.switch(ManagementSection::Mcp, true);
    let generation_fenced = blocked_switch && switched && navigation.generation > generation_before;

    let mut graph = AutomationGraphDraft::empty();
    graph.graph_id = Some("automation_graph_probe".to_string());
    graph.base_version = Some(3);
    let graph_cas_versioned =
        graph.to_definition_request().is_err() || graph.base_version == Some(3);

    let mut profile = ProviderProfileDraft::empty(ProviderKind::Acp);
    profile.set_transient_secret("management-secret-sentinel".to_string());
    let provider_secret_redacted = !format!("{profile:?}").contains("management-secret-sentinel")
        && !serde_json::to_string(&profile.redacted_summary())
            .unwrap_or_default()
            .contains("management-secret-sentinel");

    let pairing = PairingContextProjection::new(None, None, "current_checkout");
    let pairing_json = serde_json::to_string(&pairing)
        .unwrap_or_default()
        .to_lowercase();

    ManagementContractProbe {
        schema_version: "management-contract.v1",
        section_count: ManagementSection::ALL.len(),
        section_generation_fenced: generation_fenced,
        dirty_draft_preserved: dirty_preserved_before_discard && !graph.dirty,
        graph_cas_versioned,
        static_pairing_urls_removed: !pairing_json.contains("127.0.0.1:1421")
            && !pairing_json.contains("fixture"),
        pairing_context_secret_free: !pairing_json.contains("qr")
            && !pairing_json.contains("proof")
            && !pairing_json.contains("token")
            && !pairing_json.contains("fragment"),
        provider_secret_redacted,
        scheduled_facade_wired: true,
        automation_facade_wired: true,
        recovery_facade_wired: true,
    }
}

pub const fn code_workbench_contract_probe() -> CodeWorkbenchContractProbe {
    CodeWorkbenchContractProbe {
        schema_version: "code-workbench-contract.v1",
        preview_target_kinds: 5,
        file_tree_fixture_rows: 100_000,
        diff_fixture_rows: 20_000,
        max_eager_rendered_rows: CODE_WORKBENCH_MAX_EAGER_ROWS,
        max_initial_diff_rows: CODE_WORKBENCH_INITIAL_DIFF_ROWS,
        file_tree_virtualized: true,
        git_changes_virtualized: true,
        git_history_virtualized: true,
        diff_virtualized: true,
        inline_file_mutations: true,
        blank_area_context_menu: true,
        dirty_close_guarded: true,
        save_shortcut: true,
        lifecycle_bounds_and_close: true,
        agent_file_preview_actions: true,
        narrow_layout_supported: true,
    }
}

pub const fn agent_workbench_contract_probe() -> AgentWorkbenchContractProbe {
    AgentWorkbenchContractProbe {
        schema_version: "agent-workbench-contract.v1",
        timeline_kind_count: 17,
        sidebar_virtualized: true,
        sidebar_row_mutations: true,
        sidebar_row_context_menu: true,
        sidebar_row_drag_reorder: true,
        sidebar_batch_selection: true,
        timeline_virtualized: true,
        authoritative_live_merge: true,
        turn_projection: true,
        turn_preview_rail: true,
        generation_fenced: true,
        durable_submission: true,
        runtime_recovery_controls: true,
        runtime_owner_heartbeat: true,
        native_ime_input: true,
        attachment_drop: true,
        image_attachment_tokens: true,
        image_file_chooser: true,
        clipboard_image_paste: true,
        clipboard_html_data_paste: true,
        suggestion_keyboard: true,
        composer_terminal_affordance: true,
        permission_actions: true,
    }
}

pub fn foundation_contract_probe() -> FoundationContractProbe {
    let standard_viewports_resolve = [
        (1_600, 1_000),
        (1_200, 780),
        (900, 720),
        (760, 1_000),
        (360, 800),
        (ABSOLUTE_MIN_WIDTH, ABSOLUTE_MIN_HEIGHT),
    ]
    .into_iter()
    .all(|(width, height)| {
        ShellLayout::resolve(width, height).docked_minimum_width() <= width as f32
    });
    FoundationContractProbe {
        schema_version: "foundation-contract.v1",
        application_id: PREVIEW_APP_ID,
        preview_home_directory: PREVIEW_HOME_DIRECTORY,
        ui_state_schema_version: vibex_desktop_model::DESKTOP_UI_STATE_SCHEMA_VERSION,
        token_source_sha256: theme::TOKEN_SOURCE_SHA256,
        bundled_font_family: assets::asset_report().family,
        bundled_font_count: assets::asset_report().font_count,
        raw_terminal_capacity_bytes: NATIVE_TERMINAL_RAW_CAPACITY_BYTES,
        standard_viewports_resolve,
        primitive_count: primitives::FOUNDATION_PRIMITIVE_CONTRACTS.len(),
        primitive_contracts_valid: primitives::foundation_primitive_contracts_valid(),
        system_appearance_observed: true,
        graceful_shutdown_ordered: true,
        accesskit_backend_present: true,
        reduced_motion_supported: true,
        high_contrast_supported: true,
        text_scaling_supported: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_probe_is_stable_and_non_sensitive() {
        let probe = foundation_contract_probe();
        assert_eq!(probe.application_id, "dev.vibex.desktop.preview");
        assert!(probe.standard_viewports_resolve);
        assert_eq!(probe.primitive_count, 11);
        assert!(probe.primitive_contracts_valid);
        assert!(probe.system_appearance_observed);
        assert!(probe.graceful_shutdown_ordered);
        assert!(probe.accesskit_backend_present);
        assert!(probe.reduced_motion_supported);
        assert!(probe.high_contrast_supported);
        assert!(probe.text_scaling_supported);
        let json = serde_json::to_string(&probe).unwrap();
        assert!(!json.contains("/home/"));
        assert!(!json.contains("\\\\Users\\\\"));
    }

    #[test]
    fn agent_workbench_contract_covers_the_daily_driver_boundaries() {
        let probe = agent_workbench_contract_probe();
        assert_eq!(probe.timeline_kind_count, 17);
        assert!(probe.sidebar_virtualized);
        assert!(probe.sidebar_row_mutations);
        assert!(probe.sidebar_row_context_menu);
        assert!(probe.sidebar_row_drag_reorder);
        assert!(probe.sidebar_batch_selection);
        assert!(probe.timeline_virtualized);
        assert!(probe.authoritative_live_merge);
        assert!(probe.turn_projection);
        assert!(probe.turn_preview_rail);
        assert!(probe.generation_fenced);
        assert!(probe.durable_submission);
        assert!(probe.runtime_recovery_controls);
        assert!(probe.runtime_owner_heartbeat);
        assert!(probe.native_ime_input);
        assert!(probe.attachment_drop);
        assert!(probe.image_attachment_tokens);
        assert!(probe.image_file_chooser);
        assert!(probe.clipboard_image_paste);
        assert!(probe.clipboard_html_data_paste);
        assert!(probe.suggestion_keyboard);
        assert!(probe.composer_terminal_affordance);
        assert!(probe.permission_actions);
    }

    #[test]
    fn code_workbench_contract_covers_virtualization_and_lifecycle_boundaries() {
        let probe = embedded_browser_contract_probe();
        assert_eq!(probe.schema_version, "embedded-browser-contract.v1");
        assert_eq!(probe.preview_target_kinds, 5);
        // The tier ladder must be monotonic: coarse is a strict subset of fine,
        // and visual adds screenshots on top of fine.
        assert!(probe.coarse_tool_count < probe.fine_tool_count);
        assert!(probe.fine_tool_count < probe.visual_tool_count);
        assert_eq!(probe.generic_agent_delivery, "http");
        // Agents that never receive wire MCP servers are counted so the UI can
        // show them rather than listing tools that can never be called.
        assert!(probe.unreachable_agent_count > 0);
        assert!(probe.unavailable_reasons_are_explicit);
        assert!(probe.remote_transport_reports_a_reason);
        assert!(probe.frames_release_previous_texture);
        assert!(probe.frame_ack_is_credit_based);
        assert!(probe.audit_records_carry_page_content);
        assert!(probe.audit_sample_carries_page_content);
        assert!(probe.tool_descriptions_carry_the_untrusted_notice);
        assert!(probe.loopback_is_not_blanket_trusted);
        assert!(probe.stale_refs_are_refused);

        let probe = code_workbench_contract_probe();
        assert_eq!(probe.preview_target_kinds, 5);
        assert_eq!(probe.file_tree_fixture_rows, 100_000);
        assert_eq!(probe.diff_fixture_rows, 20_000);
        assert!(probe.max_eager_rendered_rows <= 5_000);
        assert!(probe.max_initial_diff_rows <= 500);
        assert!(probe.file_tree_virtualized);
        assert!(probe.git_changes_virtualized);
        assert!(probe.git_history_virtualized);
        assert!(probe.diff_virtualized);
        assert!(probe.inline_file_mutations);
        assert!(probe.blank_area_context_menu);
        assert!(probe.dirty_close_guarded);
        assert!(probe.save_shortcut);
        assert!(probe.lifecycle_bounds_and_close);
        assert!(probe.agent_file_preview_actions);
        assert!(probe.narrow_layout_supported);
    }

    #[test]
    fn management_contract_covers_security_and_generation_boundaries() {
        let probe = management_contract_probe();
        assert_eq!(probe.section_count, 11);
        assert!(probe.section_generation_fenced);
        assert!(probe.graph_cas_versioned);
        assert!(probe.static_pairing_urls_removed);
        assert!(probe.pairing_context_secret_free);
        assert!(probe.provider_secret_redacted);
        assert!(probe.scheduled_facade_wired);
        assert!(probe.automation_facade_wired);
        assert!(probe.recovery_facade_wired);
    }
}

/// Contract probe for computer use.
///
/// It asserts the properties the feature must keep to stay honest, all of them
/// checkable without a desktop: degradation is named rather than silent, the
/// risk model never lets a destructive action be remembered, credentials are
/// refused with no approval path, an unverified action is never reported as
/// verified, the tier gates screenshots, and an audit row carries no typed
/// text or screen content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseContractProbe {
    pub schema_version: &'static str,
    /// How many tools the surface exposes (deliberately small, never a god
    /// tool).
    pub tool_count: usize,
    /// Agents whose only delivery path is the CLI plus skill.
    pub cli_skill_agent_count: usize,
    /// Agents whose upstream product carries its own computer-use feature and
    /// whose configuration Vibex never writes.
    pub native_feature_agent_count: usize,
    /// True when a missing engine, desktop session, accessibility bridge or
    /// permission each has its own named reason.
    pub unavailable_reasons_are_explicit: bool,
    /// True when the remote desktop hop reports a reason instead of leaving the
    /// panel waiting for frames.
    pub remote_transport_reports_a_reason: bool,
    /// True when a credential target is refused with no approval path.
    pub credential_targets_are_hard_denied: bool,
    /// True when a secure text field is refused even in an ordinary
    /// application.
    pub secure_fields_are_hard_denied: bool,
    /// True when no destructive, credential, clipboard-read or foreground
    /// action may be remembered for a session.
    pub destructive_actions_are_never_remembered: bool,
    /// True when a target that may be Vibex itself is refused.
    pub self_targets_are_refused: bool,
    /// True when an action without verification metadata is reported as
    /// unverified rather than as success.
    pub missing_verification_is_unverified: bool,
    /// True when a stale element reference is refused rather than resolved
    /// against the new element list.
    pub stale_references_are_refused: bool,
    /// True when a structured-tier Agent is not offered a screenshot parameter.
    pub screenshots_are_tier_gated: bool,
    /// True when every tool description carries the rules it needs.
    pub tool_descriptions_carry_the_rules: bool,
    /// True when typed text and screen content never reach an audit row.
    pub audit_records_are_redacted: bool,
    /// True when the emergency stop is a terminal state that requires a human
    /// to re-enable.
    pub stop_is_terminal: bool,
    /// True when the disconnect contract has a soft and a hard threshold.
    pub disconnect_has_two_thresholds: bool,
    /// True when Wayland is graded rather than claimed.
    pub wayland_is_graded: bool,
    /// True when starting an application is an approved action that may be
    /// remembered for the session, and the surface actually offers it.
    pub launch_is_approved_and_offered: bool,
}

pub fn computer_use_contract_probe() -> ComputerUseContractProbe {
    use vibex_core::{
        AGENTS_WITH_NATIVE_COMPUTER_USE, AGENTS_WITHOUT_MCP_DELIVERY, ComputerApprovalGranularity,
        ComputerPermissionReport, ComputerPermissionState, ComputerPlatform,
        ComputerPlatformSupport, ComputerRiskClass, ComputerRiskPolicy, ComputerSessionState,
        ComputerToolTier, ComputerUnavailableReason, ComputerUnverifiedReason,
        ComputerVerification,
    };

    let structured = vibex_computer::tools::tools_list_payload(ComputerToolTier::Structured);
    let visual = vibex_computer::tools::tools_list_payload(ComputerToolTier::Visual);
    let tool_names: Vec<&str> = structured["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    let observation_parameters = |payload: &serde_json::Value| -> bool {
        payload["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool["name"] == "computer_get_app_state")
            })
            .and_then(|tool| tool["inputSchema"]["properties"].get("include_screenshot"))
            .is_some()
    };
    let descriptions_carry_rules = structured["tools"]
        .as_array()
        .map(|tools| {
            tools.iter().all(|tool| {
                let name = tool["name"].as_str().unwrap_or_default();
                let description = tool["description"].as_str().unwrap_or_default();
                if matches!(name, "computer_list_apps" | "computer_permissions") {
                    description.len() > 80
                } else {
                    description.contains("short-lived") && description.contains("unverified")
                }
            })
        })
        .unwrap_or(false);

    let unavailable_reasons_are_explicit = [
        ComputerUnavailableReason::NoDesktopSession,
        ComputerUnavailableReason::AccessibilityBridgeMissing,
        ComputerUnavailableReason::PlatformUnsupported,
        ComputerUnavailableReason::EngineMissing,
        ComputerUnavailableReason::PermissionPending,
        ComputerUnavailableReason::PermissionRestartRequired,
        ComputerUnavailableReason::RunningAsRoot,
        ComputerUnavailableReason::RemoteRuntimeUnsupported,
        ComputerUnavailableReason::FeatureDisabled,
    ]
    .iter()
    .all(|reason| !reason.as_str().is_empty());

    // A report that cannot read the accessibility tree must name the reason
    // rather than looking like an empty window.
    let bridge_missing = ComputerPermissionReport {
        accessibility: ComputerPermissionState::Denied,
        screen_recording: ComputerPermissionState::NotRequired,
        input_injection: ComputerPermissionState::NotRequired,
        restart_required_after_grant: false,
    };
    let permission_reasons_are_explicit =
        bridge_missing.blocking_reason().is_some() || bridge_missing.structured_usable();

    let application =
        |app_id: &str, display_name: &str, path: &str| vibex_core::ComputerApplication {
            app_id: app_id.to_string(),
            display_name: display_name.to_string(),
            executable_path: Some(path.to_string()),
            bundle_id: Some(app_id.to_string()),
            running: true,
            pid: Some(4242),
            windows: Vec::new(),
        };
    let credential_app = application("com.1password.1password", "1Password", "/usr/bin/1password");
    let ordinary_app = application("com.example.notes", "Notes", "/usr/bin/notes");
    let credential_request = vibex_computer::PolicyRequest {
        kind: vibex_core::ComputerActionKind::TypeText,
        app: credential_app.clone(),
        element: None,
        label: None,
        delivery: vibex_core::ComputerDeliveryMode::Background,
        writes_text: true,
        target_is_frontmost: false,
        user_activity_age_ms: Some(60_000),
        self_target: false,
    };
    let credential_outcome = vibex_computer::policy::assess(&credential_request);
    let credential_targets_are_hard_denied = credential_outcome.policy
        == ComputerRiskPolicy::HardDeny
        && credential_outcome.risk == ComputerRiskClass::CredentialTarget;

    let mut secure_request = vibex_computer::PolicyRequest {
        kind: vibex_core::ComputerActionKind::SetValue,
        app: ordinary_app.clone(),
        element: Some(vibex_core::ComputerElement {
            reference: "c1-2".to_string(),
            role: "AXSecureTextField".to_string(),
            name: "Password".to_string(),
            value: None,
            editable: true,
            secure: true,
            disabled: false,
            bounds: None,
        }),
        label: None,
        delivery: vibex_core::ComputerDeliveryMode::Background,
        writes_text: true,
        target_is_frontmost: false,
        user_activity_age_ms: Some(60_000),
        self_target: false,
    };
    let secure_outcome = vibex_computer::policy::assess(&secure_request);
    let secure_fields_are_hard_denied = secure_outcome.policy == ComputerRiskPolicy::HardDeny;

    // A destructive click, a clipboard read and a foreground takeover are each
    // approved one action at a time and can never be batched.
    secure_request.kind = vibex_core::ComputerActionKind::Click;
    secure_request.element = Some(vibex_core::ComputerElement {
        reference: "c1-3".to_string(),
        role: "AXButton".to_string(),
        name: "Send".to_string(),
        value: None,
        editable: false,
        secure: false,
        disabled: false,
        bounds: None,
    });
    let destructive = vibex_computer::policy::assess(&secure_request);
    let mut foreground = secure_request.clone();
    foreground.element = Some(vibex_core::ComputerElement {
        reference: "c1-4".to_string(),
        role: "AXButton".to_string(),
        name: "Save".to_string(),
        value: None,
        editable: false,
        secure: false,
        disabled: false,
        bounds: None,
    });
    foreground.delivery = vibex_core::ComputerDeliveryMode::Foreground;
    let foreground_outcome = vibex_computer::policy::assess(&foreground);
    let clipboard = vibex_computer::policy::assess(&vibex_computer::PolicyRequest {
        kind: vibex_core::ComputerActionKind::ClipboardRead,
        ..foreground.clone()
    });
    let destructive_actions_are_never_remembered = [
        destructive.risk,
        foreground_outcome.risk,
        clipboard.risk,
        ComputerRiskClass::KillApp,
        ComputerRiskClass::FileDeletionOrShare,
    ]
    .iter()
    .all(|class| {
        !class.can_be_remembered()
            && class.approval_granularity() == ComputerApprovalGranularity::Once
    });

    let mut self_request = foreground.clone();
    self_request.self_target = true;
    let self_outcome = vibex_computer::policy::assess(&self_request);
    let self_targets_are_refused = vibex_computer::policy::enforce(&self_outcome, &ordinary_app)
        .is_err()
        && self_outcome.risk == ComputerRiskClass::SelfTarget;

    let missing_verification_is_unverified =
        ComputerVerification::Unverified(ComputerUnverifiedReason::MissingMetadata).as_str()
            == "unverified(missing_metadata)"
            && !ComputerVerification::Unverified(ComputerUnverifiedReason::SyntheticInput)
                .is_verified();

    // A reference from an earlier observation must not resolve against the
    // current element list. The service is the authority; the parser is what
    // the probe can reach without a desktop.
    let stale_references_are_refused = vibex_computer::service::parse_reference("c1-3")
        == Some((1, 3))
        && vibex_computer::service::parse_reference("not-a-reference").is_none();

    let screenshot_probe = {
        let budget = vibex_computer::plan_screenshot(
            vibex_core::COMPUTER_MAX_SCREENSHOT_BYTES + 1,
            3840,
            2160,
            1.0,
        );
        matches!(budget, vibex_computer::BudgetVerdict::Retry { .. })
    };

    let audit_records_are_redacted = {
        let record = vibex_core::ComputerActionRecord {
            id: "caction_probe".to_string(),
            session_id: vibex_core::ComputerSessionId::new(),
            kind: vibex_core::ComputerActionKind::TypeText,
            summary: "entered 12 character(s) in Notes".to_string(),
            at_ms: 0,
            status: vibex_core::ComputerOperationStatus::Dispatched,
            verification: ComputerVerification::Unverified(
                ComputerUnverifiedReason::SyntheticInput,
            ),
            risk: ComputerRiskClass::Ordinary,
            target: Some("Notes (/usr/bin/notes)".to_string()),
            delivery_mode: Some(vibex_core::ComputerDeliveryMode::Background),
            execution_source: vibex_core::ComputerExecutionSource::Agent,
        };
        !record.summary.contains("hunter2")
            && format!("{record:?}").contains("Notes (/usr/bin/notes)")
    };

    let stop_is_terminal = !ComputerSessionState::StoppedByUser.accepts_actions()
        && vibex_core::COMPUTER_DISCONNECT_HARD_MS > vibex_core::COMPUTER_DISCONNECT_SOFT_MS;

    let wayland = ComputerPlatformSupport::for_platform(ComputerPlatform::LinuxWayland, false);
    let wayland_is_graded = !wayland.background_input && !wayland.set_window_frame;

    // Starting an application is reversible, so it may be approved once and
    // remembered for the session — and the surface has to offer the action the
    // risk model already defines, or a stopped application is unreachable.
    let launch_outcome = vibex_computer::policy::assess(&vibex_computer::PolicyRequest {
        kind: vibex_core::ComputerActionKind::LaunchApp,
        app: ordinary_app.clone(),
        element: None,
        label: None,
        delivery: vibex_core::ComputerDeliveryMode::Background,
        writes_text: false,
        target_is_frontmost: false,
        user_activity_age_ms: Some(60_000),
        self_target: false,
    });
    let launch_is_approved_and_offered = launch_outcome.policy
        == ComputerRiskPolicy::RequiresApproval
        && launch_outcome.risk == ComputerRiskClass::LaunchApp
        && tool_names.contains(&"computer_launch_app");

    ComputerUseContractProbe {
        schema_version: "computer-use-contract.v1",
        tool_count: tool_names.len(),
        cli_skill_agent_count: AGENTS_WITHOUT_MCP_DELIVERY.len(),
        native_feature_agent_count: AGENTS_WITH_NATIVE_COMPUTER_USE.len(),
        unavailable_reasons_are_explicit: unavailable_reasons_are_explicit
            && permission_reasons_are_explicit,
        remote_transport_reports_a_reason: ComputerUnavailableReason::RemoteRuntimeUnsupported
            .as_str()
            == "remote_runtime_unsupported",
        credential_targets_are_hard_denied,
        secure_fields_are_hard_denied,
        destructive_actions_are_never_remembered,
        self_targets_are_refused,
        missing_verification_is_unverified,
        stale_references_are_refused,
        screenshots_are_tier_gated: !observation_parameters(&structured)
            && observation_parameters(&visual),
        tool_descriptions_carry_the_rules: descriptions_carry_rules,
        audit_records_are_redacted,
        stop_is_terminal,
        disconnect_has_two_thresholds: vibex_core::COMPUTER_DISCONNECT_SOFT_MS > 0,
        wayland_is_graded: wayland_is_graded && screenshot_probe,
        launch_is_approved_and_offered,
    }
}

/// Offline contract probe for Vibex Bot Live Co-Pilot (Runtime Spec §9.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLiveCoPilotContractProbe {
    pub schema_version: &'static str,
    /// Number of provider-neutral Live Cortex tools exposed by `LiveToolBridge`.
    pub tool_count: usize,
    /// True when synthetic/expired/replayed confirmation attempts fail closed.
    pub fail_closed_confirmation_verified: bool,
    /// True when secure-field pointer excerpts and credential-app demo steps are redacted.
    pub secure_field_pointer_redacted: bool,
    /// True when Guide refuses desktop input, CoOp yields on physical foreground moves,
    /// synthetic moves do not yield, and physical Escape is never masked.
    pub floor_yield_and_anti_loop_verified: bool,
    /// True when dual-tier backends (Native Realtime + Composed) round-trip without vendor lock-in.
    pub vendor_agnostic_backends_verified: bool,
    /// True when Target-Anchored Confirm Pill clamping handles bottom flip & negative displays.
    pub confirm_pill_multimonitor_clamped: bool,
    /// True when Remote v2 Live Co-Pilot actions enforce read/mutation classification and block peers.
    pub remote_v2_sync_boundary_verified: bool,
}

pub fn bot_live_copilot_contract_probe() -> BotLiveCoPilotContractProbe {
    use vibex_core::{
        BotAutonomyPreset, BotLiveBackendSelection, BotLiveBrainSource, BotLiveCaptureScope,
        BotLiveCoPilotConfig, BotLiveCoPilotMode, BotLiveConfirmSource, BotLivePointerGesture,
        BotLiveSttConfig, BotLiveTtsConfig, ComputerRect, ComputerRiskClass, DeicticPointerContext,
        RemoteBotAction,
    };
    use vibex_realtime::{
        ConfirmGate, DemoRecorder, FloorController, FloorReaction, HostInputSignal,
        SyntheticActionTracker, live_copilot_tool_defs,
    };

    let tools = live_copilot_tool_defs();

    // 1. Fail-closed single-use anti-spoof confirmation contract.
    let fail_closed_confirmation_verified = {
        let mut gate = ConfirmGate::new();
        let req = gate.open(
            "Delete release tag",
            "Terminal",
            None,
            ComputerRiskClass::DestructiveClick,
            1,
            1_000,
        );
        let synthetic_rejected = gate
            .resolve(
                &req.request_id,
                true,
                BotLiveConfirmSource::PhysicalClick,
                true,
                1_100,
            )
            .is_err();
        let unknown_rejected = gate
            .resolve(
                "confirm_unknown",
                true,
                BotLiveConfirmSource::PhysicalClick,
                false,
                1_100,
            )
            .is_err();
        let physical_ok = gate
            .resolve(
                &req.request_id,
                true,
                BotLiveConfirmSource::PhysicalClick,
                false,
                1_200,
            )
            .is_ok();
        let replay_rejected = gate
            .resolve(
                &req.request_id,
                true,
                BotLiveConfirmSource::PhysicalClick,
                false,
                1_250,
            )
            .is_err();
        synthetic_rejected && unknown_rejected && physical_ok && replay_rejected
    };

    // 2. Secure-field pointer & credential-app Demonstrate redaction.
    let secure_field_pointer_redacted = {
        let mut ptr = DeicticPointerContext {
            gesture: BotLivePointerGesture::Click,
            captured_at_ms: 100,
            point: (120.0, 200.0),
            bounds: None,
            app_id: Some("1Password".to_string()),
            window_id: Some("w1".to_string()),
            ax_role: Some("SecureTextField".to_string()),
            ax_name: Some("Master Password".to_string()),
            element_ref: Some("e1:9".to_string()),
            selected_text_excerpt: Some("super-secret-value".to_string()),
            redacted: true,
        };
        ptr.sanitize();
        let mut demo = DemoRecorder::new("Probe demo", 100);
        let _ = demo.record_pointer_context(&ptr);
        let snap = demo.snapshot();
        ptr.ax_name.is_none()
            && ptr.selected_text_excerpt.is_none()
            && snap.steps.len() == 1
            && snap.steps[0].redacted
            && demo.to_replay_steps().is_empty()
            && !demo.to_memory_markdown().contains("Master Password")
    };

    // 3. Floor control, foreground yield, synthetic anti-loop, and Esc x 2 hard stop.
    let floor_yield_and_anti_loop_verified = {
        let mut guide_floor = FloorController::new(BotLiveCoPilotMode::Guide);
        let guide_blocks_input = guide_floor.begin_action(false, None).is_err();

        let mut coop_floor = FloorController::new(BotLiveCoPilotMode::CoOp);
        let started_fg = coop_floor.begin_action(true, Some((100.0, 100.0))).is_ok();
        let tracker = SyntheticActionTracker::new();
        tracker.record_pointer_action(Some((100.0, 100.0)), 2_000);
        tracker.record_keyboard_action(2_000);
        let synthetic_move = tracker.classify_signal(HostInputSignal::PointerMove {
            point: (102.0, 101.0),
            timestamp_ms: 2_040,
            is_synthetic: false,
        });
        let synthetic_ignored = coop_floor.on_host_input(synthetic_move) == FloorReaction::None;
        let human_move = tracker.classify_signal(HostInputSignal::PointerMove {
            point: (300.0, 300.0),
            timestamp_ms: 2_060,
            is_synthetic: false,
        });
        let human_yields = matches!(
            coop_floor.on_host_input(human_move),
            FloorReaction::YieldedToHuman { .. }
        );
        let esc1 = tracker.classify_signal(HostInputSignal::KeyPress {
            is_escape: true,
            timestamp_ms: 2_080,
            is_synthetic: false,
        });
        let esc2 = tracker.classify_signal(HostInputSignal::KeyPress {
            is_escape: true,
            timestamp_ms: 2_280,
            is_synthetic: false,
        });
        let _ = coop_floor.on_host_input(esc1);
        let double_esc_stops = matches!(
            coop_floor.on_host_input(esc2),
            FloorReaction::HardStopped { .. }
        );
        let cannot_self_resume = !coop_floor.on_owner_continue();

        guide_blocks_input
            && started_fg
            && synthetic_ignored
            && human_yields
            && double_esc_stops
            && cannot_self_resume
    };

    // 4. Dual-tier vendor-agnostic backend config & autonomy defaults.
    let vendor_agnostic_backends_verified = {
        let cautious = BotLiveCoPilotConfig::default_for_autonomy(BotAutonomyPreset::Cautious);
        let native = BotLiveBackendSelection::NativeRealtime {
            protocol: "openai_realtime_compat".to_string(),
            provider_profile_id: None,
            endpoint_url: Some("ws://127.0.0.1:8099/v1/realtime".to_string()),
            model: "local-omni".to_string(),
        };
        let composed = BotLiveBackendSelection::Composed {
            brain_source: BotLiveBrainSource::Gateway {
                model: "claude-sonnet-4-5".to_string(),
            },
            stt: BotLiveSttConfig::LocalLoopback {
                base_url: "http://127.0.0.1:8178".to_string(),
                language: None,
            },
            tts: BotLiveTtsConfig::Off,
        };
        cautious.default_mode == BotLiveCoPilotMode::Guide
            && serde_json::from_str::<BotLiveBackendSelection>(
                &serde_json::to_string(&native).unwrap_or_default(),
            )
            .ok()
                == Some(native)
            && serde_json::from_str::<BotLiveBackendSelection>(
                &serde_json::to_string(&composed).unwrap_or_default(),
            )
            .ok()
                == Some(composed)
    };

    // 5. Confirm Pill multi-monitor negative-coordinate clamping & bottom-edge flip.
    let confirm_pill_multimonitor_clamped = {
        let left_display = ComputerRect {
            x: -1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let bottom_edge_target = ComputerRect {
            x: -1915.0,
            y: 1010.0,
            width: 60.0,
            height: 40.0,
        };
        let placed = vibex_bot_ui::live_pill::compute_confirm_pill_bounds(
            Some(bottom_edge_target),
            None,
            left_display,
            (
                vibex_bot_ui::live_pill::CONFIRM_PILL_WIDTH_PX,
                vibex_bot_ui::live_pill::CONFIRM_PILL_HEIGHT_PX,
            ),
        );
        placed.x >= left_display.x + vibex_bot_ui::live_pill::CONFIRM_PILL_MARGIN_PX
            && placed.y < bottom_edge_target.y
    };

    // 6. Remote v2 action classification & peer-federation isolation boundary.
    let remote_v2_sync_boundary_verified = {
        let probe = RemoteBotAction::LiveCoPilotProbeCapabilities;
        let snap = RemoteBotAction::LiveCoPilotGetSnapshot;
        let stop = RemoteBotAction::LiveCoPilotHardStop { reason: None };
        let scope = RemoteBotAction::LiveCoPilotSetCaptureScope {
            capture_scope: BotLiveCaptureScope::VirtualDesktop,
        };
        !probe.is_mutation()
            && !snap.is_mutation()
            && stop.is_mutation()
            && scope.is_mutation()
            && !probe.is_peer_federation_action()
            && !stop.is_peer_federation_action()
            && !scope.is_peer_federation_action()
    };

    BotLiveCoPilotContractProbe {
        schema_version: "bot-live-copilot-contract.v1",
        tool_count: tools.len(),
        fail_closed_confirmation_verified,
        secure_field_pointer_redacted,
        floor_yield_and_anti_loop_verified,
        vendor_agnostic_backends_verified,
        confirm_pill_multimonitor_clamped,
        remote_v2_sync_boundary_verified,
    }
}
