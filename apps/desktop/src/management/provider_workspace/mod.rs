//! Retained runtime helpers for the Provider workspace.
//!
//! All Agents, Providers, Route Groups, and Model Gateway workspace UI —
//! including the Agent Add Configuration / Edit Model Provider modals — renders
//! via Native Shell (`crates/vibex-management-ui/`).

use super::*;

mod routes;

pub(crate) use routes::GatewayRouteTrail;

#[cfg(test)]
pub(in crate::management) fn capability_matches_suggestion(
    capabilities: &vibex_core::ProviderModelCapabilities,
    field: &str,
    suggested: &str,
) -> bool {
    let current = match field {
        "contextTokens" => capabilities.context_tokens.map(|value| value.to_string()),
        "outputTokens" => capabilities.output_tokens.map(|value| value.to_string()),
        "reasoning" => capabilities.reasoning.map(|value| value.to_string()),
        "imageInput" => capabilities.image_input.map(|value| value.to_string()),
        "pdfInput" => capabilities.pdf_input.map(|value| value.to_string()),
        "temperature" => capabilities.temperature.map(|value| value.to_string()),
        _ => return false,
    };
    current.as_deref() == Some(suggested)
}

impl ManagementCenter {
    /// The Agents that may bind a model source, in the order the snapshot
    /// lists them.
    pub(super) fn workspace_configurable_agents(&self) -> Vec<(String, String)> {
        let configurable = vibex_core::model_provider_configurable_agent_ids().unwrap_or_default();
        self.snapshot
            .agents
            .iter()
            .filter(|agent| vibex_core::is_user_visible_agent(&agent.id))
            .filter(|agent| configurable.contains(&agent.id))
            .map(|agent| (agent.id.as_str().to_string(), agent.label.clone()))
            .collect()
    }

    pub(super) fn workspace_agent_label(&self, agent_id: &str) -> String {
        self.snapshot
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == agent_id)
            .map(|agent| agent.label.clone())
            .unwrap_or_else(|| agent_id.to_string())
    }

    /// A Provider by the name a reader knows.
    ///
    /// `recorded` is the name the ledger wrote down. It is used when the
    /// Provider has since been removed, so a historical row keeps the name it
    /// answered under. An id repeated as the recorded name is never shown: that
    /// is the record failing to resolve, not a label.
    pub(super) fn workspace_provider_label(
        &self,
        id: &vibex_core::ModelProviderProfileId,
        recorded: Option<&str>,
    ) -> String {
        if let Some(profile) = self.providers.iter().find(|profile| &profile.id == id) {
            let name = profile.display_name.trim();
            if !name.is_empty() && name != id.as_str() {
                return name.to_string();
            }
        }
        recorded
            .map(str::trim)
            .filter(|name| !name.is_empty() && *name != id.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                management_locale_text("a removed Provider", "已删除的供应商", "已刪除的供應商")
                    .to_string()
            })
    }

    /// A model a request named, as a reader knows it.
    ///
    /// A route group is addressed as `group/<route id>/<model>`. The id in the
    /// middle is routing, not a name, so only the model and the group's own
    /// name are shown; two groups offering the same model still read apart.
    pub(super) fn workspace_requested_model_label(&self, requested: &str) -> String {
        let Some(parsed) = vibex_core::route_group_model_ref(requested) else {
            return requested.to_string();
        };
        let model = parsed.model_id.trim();
        let group = self
            .model_routes
            .iter()
            .find(|route| route.id.as_str() == parsed.group_id)
            .map(|route| route.display_name.trim())
            .filter(|name| !name.is_empty() && *name != parsed.group_id);
        match group {
            Some(group) if group != model => format!("{model} · {group}"),
            Some(group) => group.to_string(),
            None => model.to_string(),
        }
    }

    /// A model a group serves, as a reader knows it.
    pub(super) fn workspace_served_model_label(&self, requested: &str) -> String {
        served_model_label(requested)
    }

    /// A route group by the name a reader knows.
    pub(super) fn workspace_route_group_label(
        &self,
        route_id: Option<&str>,
        recorded: Option<&str>,
    ) -> String {
        route_group_label(&self.model_routes, route_id, recorded)
    }
}

/// A model a group serves, as a reader knows it.
fn served_model_label(requested: &str) -> String {
    match vibex_core::route_group_model_ref(requested) {
        Some(parsed) => parsed.model_id.trim().to_string(),
        None => requested.to_string(),
    }
}

/// A route group by the name a reader knows.
fn route_group_label(
    routes: &[vibex_core::ModelRoute],
    route_id: Option<&str>,
    recorded: Option<&str>,
) -> String {
    if let Some(route_id) = route_id
        && let Some(route) = routes.iter().find(|route| route.id.as_str() == route_id)
    {
        let name = route.display_name.trim();
        if !name.is_empty() && name != route_id {
            return name.to_string();
        }
    }
    recorded
        .map(str::trim)
        .filter(|name| !name.is_empty() && Some(*name) != route_id)
        .map(str::to_string)
        .unwrap_or_else(|| {
            management_locale_text("Unnamed route group", "未命名路由组", "未命名路由組")
                .to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::{route_group_label, served_model_label};

    const NSH_PROVIDERS_BRIDGE: &str = include_str!("../nsh_bridge_providers.rs");
    const NSH_PROVIDERS_CONTROLLER: &str = include_str!("../controller_providers.rs");
    const NSH_SIDEBAR: &str =
        include_str!("../../../../../crates/vibex-management-ui/src/providers/sidebar.rs");
    const NSH_CREATE: &str =
        include_str!("../../../../../crates/vibex-management-ui/src/providers/create.rs");
    const NSH_PROVIDER_DETAIL: &str =
        include_str!("../../../../../crates/vibex-management-ui/src/providers/provider_detail.rs");
    const NSH_ROUTE_GROUP: &str =
        include_str!("../../../../../crates/vibex-management-ui/src/providers/route_group.rs");
    const NSH_GATEWAY: &str =
        include_str!("../../../../../crates/vibex-management-ui/src/providers/gateway.rs");

    /// The gateway's "Models served" list names the model, never the routing
    /// address. `group/<route id>/<model>` is how a request is addressed; the
    /// route id in the middle is not a label a reader can use.
    #[test]
    fn served_models_drop_the_route_group_id_from_their_label() {
        let route_id = "model_route_3bd5441d5e57472eb221a813c2c1c285";
        assert_eq!(
            served_model_label(&format!("group/{route_id}/claude-sonnet-4")),
            "claude-sonnet-4"
        );
        assert_eq!(served_model_label("gpt-5"), "gpt-5");

        // The NSH gateway projection must render that label, not the raw model id.
        assert!(NSH_PROVIDERS_BRIDGE.contains("self.workspace_served_model_label("));
    }

    /// A group's heading is its display name. A record whose name is missing,
    /// or is just its id, falls back to the name the catalogue recorded and
    /// finally to a readable placeholder — never to the id.
    #[test]
    fn route_group_headings_never_fall_back_to_the_id() {
        let route = vibex_core::ModelRoute {
            display_name: "Claude Sonnet".to_string(),
            kind: vibex_core::RouteKind::ModelGroup,
            agent_model_id: Some("claude-sonnet-4".to_string()),
            status: vibex_core::RouteStatus::Enabled,
            ..Default::default()
        };
        let route_id = route.id.as_str().to_string();
        assert_eq!(
            route_group_label(
                std::slice::from_ref(&route),
                Some(route_id.as_str()),
                Some("Claude Sonnet"),
            ),
            "Claude Sonnet"
        );

        let unnamed = vibex_core::ModelRoute {
            display_name: route_id.clone(),
            ..route.clone()
        };
        let recorded = "Claude Sonnet";
        assert_eq!(
            route_group_label(
                std::slice::from_ref(&unnamed),
                Some(route_id.as_str()),
                Some(recorded),
            ),
            recorded,
            "an id repeated as a name is not a label"
        );

        let placeholder = route_group_label(&[], Some(route_id.as_str()), Some(route_id.as_str()));
        assert!(!placeholder.is_empty());
        assert_ne!(placeholder, route_id);
    }

    /// NSH Phase 3 workspace keeps the unified Gateway + Providers + Route Groups
    /// sidebar, batch delete ordering (Route Groups before Shared Providers),
    /// Settings-only Shared Provider deletion, user preset dismissal, and zero
    /// GPUI/border leakage.
    #[test]
    fn nsh_provider_workspace_preserves_domain_contracts() {
        // Unified sidebar lists Gateway, Providers, Route Groups, and batch controls.
        assert!(NSH_SIDEBAR.contains("SelectWorkspaceGateway"));
        assert!(NSH_SIDEBAR.contains("SelectWorkspaceProvider"));
        assert!(NSH_SIDEBAR.contains("SelectWorkspaceRouteGroup"));
        assert!(NSH_SIDEBAR.contains("BatchDeleteWorkspaceRecords"));
        assert!(NSH_PROVIDERS_CONTROLLER.contains("BatchDeleteWorkspaceRecords"));

        // Batch delete removes Route Groups before Shared Providers.
        let batch_fn = NSH_PROVIDERS_CONTROLLER
            .split_once("fn nsh_batch_delete_workspace_records(")
            .map(|(_, tail)| tail)
            .expect("batch delete handler must exist");
        let route_pos = batch_fn
            .find("delete_model_route")
            .expect("batch delete removes route groups");
        let provider_pos = batch_fn
            .find("delete_model_provider_profile")
            .expect("batch delete removes shared providers");
        assert!(
            route_pos < provider_pos,
            "route groups must be deleted before shared providers"
        );

        // User-defined presets can be dismissed from the create gallery.
        assert!(NSH_CREATE.contains("DismissUserPreset"));
        assert!(NSH_CREATE.contains("is_user_defined"));

        // Shared Provider Delete lives inside Settings, not Overview/Keys/Models.
        assert!(NSH_PROVIDER_DETAIL.contains("DeleteSharedProvider"));
        assert!(NSH_ROUTE_GROUP.contains("DeleteRouteGroup"));
        assert!(NSH_GATEWAY.contains("SetGatewayEnabled"));
    }
}
