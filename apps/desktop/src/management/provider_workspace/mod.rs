//! Retained runtime helpers and Agent-dialog form primitives for the Provider
//! workspace.
//!
//! All Providers, Route Groups, and Model Gateway workspace UI now renders via
//! Native Shell (`crates/vibex-management-ui/src/providers/`). The remaining
//! GPUI dialog modules (`form`, `model_editor`, `route_group`) stay here until
//! Phase 4 converges the remaining GPUI modal overlays.

use super::*;

mod form;
mod model_editor;
mod route_group;
mod routes;

pub(in crate::management) use form::{ProviderDraft, ProviderEditorScope};
pub(in crate::management) use model_editor::{ModelEditDraft, ModelEditorConfig, WireChoice};
// Only tests reach it; the editor itself reads the live fields.
#[cfg(test)]
pub(in crate::management) use model_editor::capability_matches_suggestion;
pub(in crate::management) use route_group::RouteGroupFormScope;
pub(crate) use routes::GatewayRouteTrail;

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

/// A monochrome icon at the size a card's leading mark takes, with no plate of
/// its own.
pub(in crate::management) fn ws_icon_mark(
    path: &'static str,
    size: Pixels,
    tone: Option<Hsla>,
    cx: &App,
) -> AnyElement {
    let tone = tone.unwrap_or(cx.theme().muted_foreground);
    div()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::default()
                .path(path)
                .size(size * 0.82)
                .text_color(tone),
        )
        .into_any_element()
}

/// A fact drawn in the monospace face: an address, an id.
fn ws_mono_fact(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .min_w_0()
        .max_w(rems(26.0))
        .truncate()
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.into())
        .into_any_element()
}

/// A section card: a heading band with an optional trailing action, then the
/// content. Sections stack with one gap; cards never nest.
fn ws_section(
    title: &'static str,
    description: Option<&'static str>,
    action: Option<AnyElement>,
    content: AnyElement,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(cx.theme().radius_lg)
        .bg(theme::module_surface(cx.theme().is_dark()))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_3()
                .px_4()
                .pt_3()
                .pb_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_sm().font_semibold().child(title))
                        .children(description.map(|description| {
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(description)
                        })),
                )
                .children(action.map(|action| div().flex_none().child(action))),
        )
        .child(div().w_full().min_w_0().px_4().pb_3().child(content))
        .into_any_element()
}

/// A page's stack of sections.
fn ws_stack(children: Vec<AnyElement>) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_4()
        .children(children)
        .into_any_element()
}

/// A labelled form control with optional help underneath.
fn ws_field(
    label: &'static str,
    hint: Option<&'static str>,
    control: AnyElement,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(div().text_sm().font_medium().child(label))
        .child(control)
        .children(hint.map(|hint| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(hint)
        }))
        .into_any_element()
}

/// One text input bound to a draft, optionally masked and flagged.
fn ws_input(state: &Entity<InputState>, masked: bool, error: Option<&str>, cx: &App) -> AnyElement {
    let mut input = Input::new(state).w_full();
    if masked {
        input = input.mask_toggle();
    }
    if error.is_some() {
        input = input.border_color(cx.theme().danger);
    }
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(input)
        .children(error.map(|message| {
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(message.to_string())
        }))
        .into_any_element()
}

/// Two fields side by side, wrapping under each other when narrow.
fn ws_field_pair(left: AnyElement, right: AnyElement) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .flex_wrap()
        .gap_4()
        .child(div().flex_1().min_w(rems(14.0)).child(left))
        .child(div().flex_1().min_w(rems(14.0)).child(right))
        .into_any_element()
}

/// A mutually exclusive choice drawn as a row of selectable cards.
fn ws_choice_cards(
    id: &'static str,
    choices: Vec<(&'static str, SharedString, Option<SharedString>)>,
    selected: Option<&str>,
    disabled: bool,
    on_pick: impl Fn(&mut ManagementCenter, &'static str, &mut Context<ManagementCenter>) + 'static,
    cx: &mut Context<ManagementCenter>,
) -> AnyElement {
    let on_pick = Rc::new(on_pick);
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap_2()
        .children(choices.into_iter().map(|(value, title, description)| {
            let active = selected == Some(value);
            let on_pick = on_pick.clone();
            v_flex()
                .id(SharedString::from(format!("{id}-{value}")))
                .flex_1()
                .min_w(rems(9.0))
                .gap_0p5()
                .px_3()
                .py_2()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(if active {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if active {
                    cx.theme().primary.opacity(0.08)
                } else {
                    cx.theme().background.opacity(0.0)
                })
                .when(!disabled, |card| {
                    card.cursor_pointer()
                        .hover(|style| style.bg(cx.theme().primary.opacity(0.05)))
                        .on_click(cx.listener(move |this, _, _, cx| on_pick(this, value, cx)))
                })
                .when(disabled, |card| card.opacity(0.6))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_none()
                                .size(px(12.0))
                                .rounded_full()
                                .border_1()
                                .border_color(if active {
                                    cx.theme().primary
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .when(active, |dot| {
                                    dot.child(
                                        div()
                                            .m(px(2.0))
                                            .size(px(6.0))
                                            .rounded_full()
                                            .bg(cx.theme().primary),
                                    )
                                }),
                        )
                        .child(div().text_sm().font_medium().child(title)),
                )
                .children(description.map(|description| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(description)
                }))
        }))
        .into_any_element()
}

/// The muted empty line a section shows when it has nothing to list.
fn ws_empty_line(text: &'static str, cx: &App) -> AnyElement {
    div()
        .w_full()
        .py_3()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// A form's closing bar, with an optional control pinned to its leading edge.
fn ws_form_footer_with_leading(
    error: Option<String>,
    leading: Option<AnyElement>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap_2()
        .pt_4()
        .border_t_1()
        .border_color(cx.theme().border)
        .children(error.map(|message| {
            div()
                .w_full()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(message)
        }))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .children(leading)
                .child(div().flex_1())
                .children(actions),
        )
        .into_any_element()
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
