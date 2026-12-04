//! The configuration centre's Provider workspace.
//!
//! One page owns three kinds of record — the shared Providers, the route
//! groups that compose them, and the gateway that serves the groups — so they
//! share one left column and one detail frame. Every detail view is drawn the
//! same way: an identity header, underline tabs, then section cards. The
//! records, their mutations and their drafts stay on [`ManagementCenter`];
//! this module only decides how they read.

use super::*;

mod batch;
mod create;
mod form;
mod gateway;
mod model_editor;
mod model_import;
mod provider;
mod route_group;
mod route_stage;
mod routes;
mod routes_delegate;
mod sidebar;

pub(in crate::management) use form::{ProviderDraft, ProviderEditorScope};
pub(in crate::management) use model_editor::{
    ModelEditDraft, ModelEditorConfig, WireChoice, all_wire_choices,
};
// Only tests reach it; the editor itself reads the live fields.
#[cfg(test)]
pub(in crate::management) use model_editor::capability_matches_suggestion;
pub(in crate::management) use model_import::ProviderModelImportDraft;
pub(in crate::management) use provider::ProviderModelsList;
pub(in crate::management) use route_group::RouteGroupFormScope;
pub(crate) use route_stage::RouteStage;
pub(crate) use routes::GatewayRouteTrail;
pub(in crate::management) use routes_delegate::RouteRequestsTableDelegate;

/// The records table's state, so the view can hold it by name.
pub(in crate::management) type RouteRequestsTable =
    gpui_component::table::TableState<RouteRequestsTableDelegate>;

pub(in crate::management) use sidebar::workspace_agent_logos;

impl ManagementCenter {
    /// The detail pane: whichever record the left column selected, or the
    /// draft the page is authoring.
    pub(super) fn render_provider_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Authoring replaces the detail pane so the list the new record lands
        // in stays visible beside it.
        let owns_scroll = self.provider_workspace_detail_owns_scroll();
        let page = if self.provider_create_page_open {
            self.render_workspace_provider_create(window, cx)
        } else if self.route_group_page_open {
            self.render_workspace_route_group_editor(window, cx)
        } else if self.selected_global_provider_id.as_deref() == Some(GATEWAY_ROW_ID) {
            self.render_workspace_gateway(window, cx)
        } else if self.providers_sidebar_tab == ProviderSidebarTab::RouteGroups {
            self.render_workspace_route_group(window, cx)
        } else {
            let selected = self.selected_global_provider_id.clone();
            match self
                .shared_providers()
                .into_iter()
                .find(|row| Some(row.profile.id.as_str()) == selected.as_deref())
            {
                Some(row) => self.render_workspace_provider(row, window, cx),
                // No selection, or a Provider that has gone away, resolves to
                // the gateway: it is the page's default subject.
                None => self.render_workspace_gateway(window, cx),
            }
        };
        div()
            .id("management-provider-workspace")
            .w_full()
            .min_w_0()
            .when(owns_scroll, |workspace| workspace.h_full().min_h_0())
            .child(page)
            .into_any_element()
    }

    /// Whether the record page on screen owns the right pane's scroll.
    ///
    /// The three detail pages pin their header and tabs and scroll only their
    /// body. The authoring pages are long forms, so they keep the pane's own
    /// scroll instead.
    pub(super) fn provider_workspace_detail_owns_scroll(&self) -> bool {
        management_primary_section(self.navigation.active) == ManagementSection::Providers
            && !self.provider_create_page_open
            && !self.route_group_page_open
    }

    /// Selects one Provider in the left column.
    fn select_workspace_provider(&mut self, id: String, cx: &mut Context<Self>) {
        self.hide_route_group_page_draft(cx);
        self.selected_global_provider_id = Some(id);
        self.selected_global_route_id = None;
        self.providers_sidebar_tab = ProviderSidebarTab::Providers;
        self.provider_create_page_open = false;
        self.route_group_page_open = false;
        self.workspace_detail_scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.workspace_route_members_scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// Selects one route group in the left column.
    fn select_workspace_route_group(&mut self, id: String, cx: &mut Context<Self>) {
        self.hide_route_group_page_draft(cx);
        self.selected_global_route_id = Some(id);
        self.selected_global_provider_id = None;
        self.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
        self.provider_create_page_open = false;
        self.route_group_page_open = false;
        self.workspace_detail_scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.workspace_route_members_scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// Selects the gateway in the left column.
    fn select_workspace_gateway(&mut self, cx: &mut Context<Self>) {
        self.hide_route_group_page_draft(cx);
        self.selected_global_provider_id = Some(GATEWAY_ROW_ID.to_string());
        self.selected_global_route_id = None;
        self.providers_sidebar_tab = ProviderSidebarTab::Providers;
        self.provider_create_page_open = false;
        self.route_group_page_open = false;
        self.workspace_detail_scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.workspace_route_members_scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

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

    fn workspace_agent_label(&self, agent_id: &str) -> String {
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
    fn workspace_provider_label(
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
    fn workspace_requested_model_label(&self, requested: &str) -> String {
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
    fn workspace_served_model_label(&self, requested: &str) -> String {
        served_model_label(requested)
    }

    /// A route group by the name a reader knows.
    fn workspace_route_group_label(
        &self,
        route_id: Option<&str>,
        recorded: Option<&str>,
    ) -> String {
        route_group_label(&self.model_routes, route_id, recorded)
    }

    /// The traffic range as a menu button, shared by every traffic view so a
    /// change on one page holds on the others.
    fn workspace_range_menu(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let active = self.traffic_range;
        let center = cx.weak_entity();
        Button::new(id)
            .small()
            .secondary()
            .icon(Icon::default().path("icons/vibex/clock.svg"))
            .label(active.label())
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for range in TrafficRange::ALL {
                    let center = center.clone();
                    menu = menu.item(
                        PopupMenuItem::new(range.label())
                            .checked(range == active)
                            .on_click(move |_, _, cx| {
                                center
                                    .update(cx, |this, cx| {
                                        this.traffic_range = range;
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}

/// A model a group serves, as a reader knows it.
///
/// A group model is addressed as `group/<route id>/<model>`, and the id in the
/// middle is routing rather than a name. The row that lists a group's models
/// already names the group, so only the model part belongs in the label.
fn served_model_label(requested: &str) -> String {
    match vibex_core::route_group_model_ref(requested) {
        Some(parsed) => parsed.model_id.trim().to_string(),
        None => requested.to_string(),
    }
}

/// A route group by the name a reader knows.
///
/// `recorded` is the name the gateway catalogue wrote down. An empty name, or
/// the group id repeated as a name, is a record failing to resolve rather than
/// a label, so it is never shown.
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

/// The figures every traffic view reports, computed once per view.
struct WorkspaceTraffic {
    total: usize,
    succeeded: usize,
    tokens: u64,
    p50: Option<i64>,
    p95: Option<i64>,
    top_error: Option<(u16, usize)>,
}

impl WorkspaceTraffic {
    fn collect<'a>(requests: impl Iterator<Item = &'a vibex_core::GatewayRequestSummary>) -> Self {
        let requests = requests.collect::<Vec<_>>();
        let succeeded = requests
            .iter()
            .filter(|request| request.status.is_some_and(|status| status < 400))
            .count();
        let tokens = requests.iter().map(|request| request.total_tokens).sum();
        let latencies = requests
            .iter()
            .filter_map(|request| request.latency_ms)
            .collect::<Vec<_>>();
        let mut errors = BTreeMap::<u16, usize>::new();
        for request in &requests {
            if let Some(status) = request.status.filter(|status| *status >= 400) {
                *errors.entry(status).or_default() += 1;
            }
        }
        Self {
            total: requests.len(),
            succeeded,
            tokens,
            p50: management_percentile(latencies.clone(), 0.5),
            p95: management_percentile(latencies, 0.95),
            top_error: errors.into_iter().max_by_key(|(_, count)| *count),
        }
    }

    fn success_caption(&self) -> String {
        if self.total == 0 {
            management_locale_text("No traffic yet", "还没有流量", "還沒有流量").to_string()
        } else {
            format!(
                "{} {:.0}%",
                management_locale_text("Success", "成功率", "成功率"),
                self.succeeded as f64 * 100.0 / self.total as f64
            )
        }
    }

    fn latency(value: Option<i64>) -> String {
        value
            .map(|value| format!("{value} ms"))
            .unwrap_or_else(|| "—".to_string())
    }

    fn top_error_label(&self) -> String {
        self.top_error
            .map(|(status, count)| format!("HTTP {status} × {count}"))
            .unwrap_or_else(|| {
                management_locale_text("No errors", "没有错误", "沒有錯誤").to_string()
            })
    }

    /// The four tiles a traffic view leads with.
    fn tiles(&self, cx: &App) -> AnyElement {
        ws_tile_row(vec![
            management_stat_tile(
                management_locale_text("Requests", "请求", "請求"),
                self.total.to_string(),
                self.success_caption(),
                None,
                true,
                cx,
            ),
            management_stat_tile(
                management_locale_text("Latency p50", "延迟 p50", "延遲 p50"),
                Self::latency(self.p50),
                format!("p95 {}", Self::latency(self.p95)),
                None,
                true,
                cx,
            ),
            management_stat_tile(
                "Token",
                gateway_token_count(self.tokens),
                management_locale_text("Counted by the gateway", "网关计数", "閘道計數")
                    .to_string(),
                None,
                true,
                cx,
            ),
            management_stat_tile(
                management_locale_text("Errors", "错误", "錯誤"),
                (self.total - self.succeeded).to_string(),
                self.top_error_label(),
                (self.total > self.succeeded).then(|| cx.theme().warning),
                true,
                cx,
            ),
        ])
    }
}

/// A row of stat tiles that wraps when the pane narrows.
fn ws_tile_row(tiles: Vec<AnyElement>) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap_3()
        .children(tiles)
        .into_any_element()
}

/// A monochrome icon at the size a card's leading mark takes, with no plate of
/// its own. The glyph is drawn a little inside its slot so a line icon reads at
/// the same weight as the filled brand marks it lines up with; the rounded
/// plate stays reserved for an identity header, where it anchors the page
/// instead of outlining every row.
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

/// A square plate behind a monochrome icon: the leading mark of an identity
/// header that has no logo of its own (the gateway, a route group).
fn ws_icon_tile(path: &'static str, size: Pixels, tone: Option<Hsla>, cx: &App) -> AnyElement {
    let tone = tone.unwrap_or(cx.theme().muted_foreground);
    div()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(cx.theme().radius_lg)
        .bg(tone.opacity(0.12))
        .child(Icon::default().path(path).size(size * 0.5).text_color(tone))
        .into_any_element()
}

/// The identity header every detail view opens with.
///
/// The mark and the title lead; one muted line of facts sits under the
/// title; the commands that act on the whole record hold the trailing edge.
fn ws_page_header(
    mark: AnyElement,
    title: AnyElement,
    facts: AnyElement,
    actions: AnyElement,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_3()
        .child(mark)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(title)
                .child(facts),
        )
        .child(h_flex().flex_none().items_center().gap_2().child(actions))
        .into_any_element()
}

/// A title with the badges that qualify it.
fn ws_title(text: impl Into<SharedString>, badges: Vec<AnyElement>) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xl()
                .font_semibold()
                .child(text.into()),
        )
        .children(
            badges
                .into_iter()
                .map(|badge| div().flex_none().child(badge)),
        )
        .into_any_element()
}

/// One muted line of facts separated by middle dots.
fn ws_facts(items: Vec<AnyElement>, cx: &App) -> AnyElement {
    let mut line = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .flex_wrap()
        .gap_x_2()
        .gap_y_0p5()
        .text_xs()
        .text_color(cx.theme().muted_foreground);
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            line = line.child(div().flex_none().child("·"));
        }
        line = line.child(item);
    }
    line.into_any_element()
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

/// A coloured dot beside the word it stands for; colour never carries the
/// state alone.
fn ws_state_fact(label: impl Into<SharedString>, color: Hsla) -> AnyElement {
    h_flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(div().size(px(6.0)).rounded_full().bg(color))
        .child(div().text_color(color).child(label.into()))
        .into_any_element()
}

/// Underline tabs under a detail header.
fn ws_tabs(
    id: &'static str,
    labels: Vec<&'static str>,
    selected: usize,
    on_click: impl Fn(&mut ManagementCenter, usize, &mut Window, &mut Context<ManagementCenter>)
    + 'static,
    cx: &mut Context<ManagementCenter>,
) -> AnyElement {
    TabBar::new(id)
        .w_full()
        .underline()
        .selected_index(selected)
        .children(labels.into_iter().map(|label| {
            Tab::new()
                .aria_label(label)
                .child(div().text_sm().child(label))
        }))
        .on_click(
            cx.listener(move |this, index: &usize, window, cx| on_click(this, *index, window, cx)),
        )
        .into_any_element()
}

/// A detail page whose identity header and tabs stay put while the body moves.
///
/// The header and tab bar are `flex_none`, so they keep their height; the body
/// takes the rest and owns the scroll. A reader can therefore reach any section
/// of a long page without losing the record's name or the way to another tab.
fn ws_detail_page(
    id: &'static str,
    header: AnyElement,
    tabs: AnyElement,
    body: AnyElement,
    scroll: &ScrollHandle,
) -> AnyElement {
    ws_detail_page_with_body(id, header, tabs, body, Some(scroll))
}

/// The same page for a tab whose body is already a full-height layout.
///
/// The Members tab sizes its card to the page and scrolls inside that card, so
/// wrapping it in the page's scroll would make the card's height indefinite
/// again and let its content run past the footer.
fn ws_detail_page_fixed(
    id: &'static str,
    header: AnyElement,
    tabs: AnyElement,
    body: AnyElement,
) -> AnyElement {
    ws_detail_page_with_body(id, header, tabs, body, None)
}

fn ws_detail_page_with_body(
    id: &'static str,
    header: AnyElement,
    tabs: AnyElement,
    content: AnyElement,
    scroll: Option<&ScrollHandle>,
) -> AnyElement {
    let mut body = div()
        .id(SharedString::from(format!("{id}-body")))
        .relative()
        .w_full()
        .min_h_0()
        .flex_1();
    if let Some(scroll) = scroll {
        body = body.track_scroll(scroll).overflow_y_scroll();
    }
    // A page's cards fill the body whenever it is taller than them. A card
    // that owns a scroll area of its own (a table's rows, say) needs the body
    // to be a definite height for that area to measure against, and the
    // stretch is what gives it one.
    let stack = v_flex().w_full().min_w_0().gap_4().flex_1().child(content);
    let stack = if scroll.is_some() {
        // A scrolling page lets the stack grow past the body; that overflow is
        // what the body scrolls through.
        stack
    } else {
        // A fixed page is capped at the body's height instead. Without the
        // floor a page that sizes itself to the body (`h_full`) would resolve
        // against the stack's content height, pushing the page's pinned footer
        // and its own scroll region below the visible edge.
        stack.min_h_0()
    };
    // The same stack, which the body scrolls once the cards outgrow it. The
    // bar is pinned only after the body owns the stack: attached to the scroll
    // region itself it would ride up with the cards, and pinning before the
    // child is added would leave the scroller empty.
    let body = body.flex().flex_col().child(stack);
    let body = match scroll {
        Some(scroll) => body
            .pinned_scrollbar(scroll, ScrollbarAxis::Vertical)
            .into_any_element(),
        None => body.into_any_element(),
    };
    v_flex()
        .id(id)
        .debug_selector(|| "management-detail-page".to_string())
        .size_full()
        .min_w_0()
        .min_h_0()
        .gap_4()
        .child(div().w_full().min_w_0().flex_none().child(header))
        .child(div().w_full().min_w_0().flex_none().child(tabs))
        .child(body)
        .into_any_element()
}

/// How a section card relates to the height its page has left.
enum SectionFill {
    /// The card sizes to its own content, and the page scrolls past it.
    Content,
    /// The card takes the height the page leaves, so a scrolling body inside
    /// it has a definite height to measure against. `floor` is the least
    /// height it keeps when the cards above have taken the page.
    Page {
        debug_id: &'static str,
        floor: Option<Pixels>,
    },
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
    ws_section_with_fill(
        SectionFill::Content,
        title,
        description,
        action,
        content,
        cx,
    )
}

/// The same card, sized to the remaining page height.
///
/// A page that pins its footer uses this: the card takes the space the footer
/// leaves, and its content owns whatever scrolling is left inside it.
fn ws_section_fill(
    debug_id: &'static str,
    title: &'static str,
    description: Option<&'static str>,
    action: Option<AnyElement>,
    content: AnyElement,
    cx: &App,
) -> AnyElement {
    ws_section_with_fill(
        SectionFill::Page {
            debug_id,
            floor: None,
        },
        title,
        description,
        action,
        content,
        cx,
    )
}

/// The same card, stretched into the page but never shorter than `floor`.
///
/// A card that stacks a scrolling body between its header and its footer is
/// crushed to those two bands once the content above it has taken the whole
/// page. The floor keeps its scroll region real and lets the page scroll to
/// the rest of the card instead.
fn ws_section_fill_at_least(
    debug_id: &'static str,
    floor: Pixels,
    title: &'static str,
    description: Option<&'static str>,
    action: Option<AnyElement>,
    content: AnyElement,
    cx: &App,
) -> AnyElement {
    ws_section_with_fill(
        SectionFill::Page {
            debug_id,
            floor: Some(floor),
        },
        title,
        description,
        action,
        content,
        cx,
    )
}

fn ws_section_with_fill(
    fill: SectionFill,
    title: &'static str,
    description: Option<&'static str>,
    action: Option<AnyElement>,
    content: AnyElement,
    cx: &App,
) -> AnyElement {
    let (fill, debug_id, floor) = match fill {
        SectionFill::Content => (false, None, None),
        SectionFill::Page { debug_id, floor } => (true, Some(debug_id), floor),
    };
    v_flex()
        .w_full()
        .min_w_0()
        .when(fill, |section| section.flex_1().min_h_0())
        .when_some(floor, |section, floor| section.min_h(floor))
        .when_some(debug_id, |section, id| {
            section.debug_selector(move || id.to_string())
        })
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
        .child(
            div()
                .w_full()
                .min_w_0()
                .px_4()
                .pb_3()
                .when(fill, |body| body.flex().flex_col().flex_1().min_h_0())
                .child(content),
        )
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

/// A mutually exclusive choice drawn as a row of selectable cards: each says
/// what it is and what it does, so the decision is made before the click.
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

/// A list row with a leading mark, a title and subtitle, and trailing
/// controls; rows inside one section are separated by hairlines.
fn ws_row(
    id: SharedString,
    mark: AnyElement,
    title: AnyElement,
    subtitle: Option<AnyElement>,
    trailing: AnyElement,
    first: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_3()
        .py_2p5()
        .when(!first, |row| {
            row.border_t_1()
                .border_color(cx.theme().border.opacity(0.6))
        })
        .child(mark)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(title)
                .children(subtitle),
        )
        .child(h_flex().flex_none().items_center().gap_2().child(trailing))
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

/// The bottom band of a form: the error, then Cancel and the commit.
fn ws_form_footer(error: Option<String>, actions: Vec<AnyElement>, cx: &App) -> AnyElement {
    ws_form_footer_with_leading(error, None, actions, cx)
}

/// A form's closing bar, with an optional control pinned to its leading edge.
///
/// The trailing actions stay on one spine whether or not the leading slot is
/// filled: the slot is reserved rather than collapsed, so a dialog that gains a
/// way back does not shift its commit button.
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

/// A page whose subject is a draft: its title, one-line purpose, then the form.
fn ws_authoring_page(
    id: &'static str,
    mark: Option<AnyElement>,
    title: impl Into<SharedString>,
    description: &'static str,
    body: AnyElement,
    cx: &App,
) -> AnyElement {
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .gap_5()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_3()
                .children(mark)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(div().text_xl().font_semibold().child(title.into()))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(description),
                        ),
                ),
        )
        .child(body)
        .into_any_element()
}

/// The Agents that use a model source and the ones that could.
///
/// Each Agent is a capsule carrying its logo and name; a filled capsule says
/// the source is enabled for it and clicking the capsule is the toggle. The
/// default marker rides inside the capsule it belongs to.
struct WorkspaceAgentRow {
    agent_id: String,
    label: String,
    bound: bool,
    is_default: bool,
}

/// Sets an Agent's default model source from a capsule's star.
type AgentDefaultSetter = Rc<dyn Fn(&mut ManagementCenter, String, &mut Context<ManagementCenter>)>;
/// Binds or unbinds an Agent from a model source.
type AgentSourceBinder =
    Rc<dyn Fn(&mut ManagementCenter, String, bool, &mut Window, &mut Context<ManagementCenter>)>;

impl ManagementCenter {
    /// The Agents a Provider or a route group is enabled for.
    ///
    /// The list is a wrapped row of [`management_agent_capsule`]s: every Agent
    /// that can use the source is one click away, its state is the capsule's
    /// own fill, and the default marker sits inside the capsule it qualifies.
    /// A trailing star on a bound, non-default capsule sets that default
    /// without changing the binding.
    fn render_workspace_agent_list(
        &self,
        id_prefix: &'static str,
        rows: Vec<WorkspaceAgentRow>,
        on_set_default: AgentDefaultSetter,
        on_toggle: AgentSourceBinder,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = self.mutation.is_some();
        if rows.is_empty() {
            return ws_empty_line(
                management_locale_text(
                    "No Agent can use a model source yet. Add an Agent first.",
                    "还没有可以使用模型来源的 Agent，请先添加 Agent。",
                    "還沒有可以使用模型來源的 Agent，請先新增 Agent。",
                ),
                cx,
            );
        }
        let mut capsules = h_flex().w_full().min_w_0().flex_wrap().gap_2();
        for row in rows {
            let agent_id = row.agent_id.clone();
            let toggle_agent = agent_id.clone();
            let toggle = on_toggle.clone();
            let bound = row.bound;
            let state_label = if bound {
                management_locale_text("Enabled", "已启用", "已啟用")
            } else {
                management_locale_text("Disabled", "未启用", "未啟用")
            };
            let tooltip = format!(
                "{} · {}",
                row.label,
                if row.is_default {
                    management_locale_text("Default", "默认", "預設")
                } else {
                    state_label
                }
            );
            // The star is the capsule's own trailing mark: filled when this
            // Agent's default model source is here, outlined when the binding
            // exists but something else is the default. A press on the outline
            // promotes it without toggling the binding, so it stops at the star.
            let mark = if row.is_default {
                Some(agent_capsule_star(
                    SharedString::from(format!("{id_prefix}-agent-default-mark-{agent_id}")),
                    true,
                    true,
                    None,
                    cx,
                ))
            } else if bound {
                let default_agent = agent_id.clone();
                let on_default = on_set_default.clone();
                Some(agent_capsule_star(
                    SharedString::from(format!("{id_prefix}-agent-default-{agent_id}")),
                    false,
                    pending,
                    Some(Rc::new(cx.listener(move |this, _, _, cx| {
                        on_default(this, default_agent.clone(), cx)
                    }))),
                    cx,
                ))
            } else {
                None
            };
            let capsule = management_agent_capsule(
                AgentCapsule::new(
                    SharedString::from(format!("{id_prefix}-agent-{agent_id}")),
                    &agent_id,
                    row.label,
                    bound,
                    SharedString::from(tooltip),
                )
                .disabled(pending)
                .trailing(mark),
                cx.listener(move |this, _, window, cx| {
                    toggle(this, toggle_agent.clone(), !bound, window, cx)
                }),
                cx,
            );
            capsules = capsules.child(capsule);
        }
        capsules.into_any_element()
    }
}

/// Whether the shared tab bar uses the underline variant.
#[cfg(test)]
fn ws_tabs_are_underlined() -> bool {
    include_str!("mod.rs")
        .split_once("fn ws_tabs(")
        .is_some_and(|(_, tail)| {
            tail.split_once("\n}\n")
                .is_some_and(|(body, _)| body.contains(".underline()"))
        })
}

#[cfg(test)]
mod tests {
    use super::{route_group_label, served_model_label};

    const SIDEBAR: &str = include_str!("sidebar.rs");
    const PROVIDER: &str = include_str!("provider.rs");
    const ROUTE_GROUP: &str = include_str!("route_group.rs");
    const GATEWAY: &str = include_str!("gateway.rs");
    const CREATE: &str = include_str!("create.rs");

    /// The left column lists every record the page owns at once: the gateway,
    /// then foldable Provider and route-group sections, with no tab bar that
    /// hides half of them.
    #[test]
    fn the_left_column_lists_gateway_providers_and_groups_together() {
        assert!(!SIDEBAR.contains("TabBar::new"));
        let gateway = SIDEBAR.find("render_workspace_gateway_row(cx)").unwrap();
        let providers = SIDEBAR.find("management-workspace-providers-head").unwrap();
        let routes = SIDEBAR.find("management-workspace-routes-head").unwrap();
        assert!(gateway < providers && providers < routes);
        assert!(SIDEBAR.contains("workspace_providers_folded"));
        assert!(SIDEBAR.contains("workspace_routes_folded"));
        // One New command adds any record, and import sits beside it.
        assert!(SIDEBAR.contains("open_provider_create_page(None, window, cx)"));
        assert!(SIDEBAR.contains("open_route_group_page_editor(window, cx)"));
        assert!(SIDEBAR.contains("import_shared_providers("));
    }

    /// An empty list invites the first record with the same dashed card the
    /// Agent detail's model Provider panel draws, not a paragraph.
    #[test]
    fn an_empty_column_offers_a_dashed_add_card() {
        assert!(SIDEBAR.contains("fn render_workspace_sidebar_add_card("));
        let empty_states = SIDEBAR
            .split("if providers.is_empty() {")
            .nth(1)
            .and_then(|tail| tail.split("for row in &providers").next())
            .expect("the Provider empty state should remain inspectable");
        assert!(empty_states.contains("render_workspace_sidebar_add_card("));
        assert!(empty_states.contains("management-workspace-providers-empty"));
        // A filtered list is a different answer: nothing matches, and the
        // invitation to add would be the wrong one.
        assert!(empty_states.contains("render_workspace_sidebar_empty("));
        let routes = SIDEBAR
            .split("if routes.is_empty() {")
            .nth(1)
            .and_then(|tail| tail.split("for row in &routes").next())
            .expect("the route-group empty state should remain inspectable");
        assert!(routes.contains("render_workspace_sidebar_add_card("));
        assert!(routes.contains("management-workspace-routes-empty"));

        let card = SIDEBAR
            .split_once("fn render_workspace_sidebar_add_card(")
            .and_then(|(_, tail)| tail.split_once("/// The pinned gateway row."))
            .map(|(body, _)| body)
            .expect("the add card should remain inspectable");
        assert!(card.contains("paint_empty_source_border("));
        assert!(card.contains("Icon::new(IconName::Plus)"));
        assert!(card.contains(".on_click(on_click)"));
        // The card is one line: the section heading above it already names the
        // list, so a caption underneath would restate context instead of
        // adding a decision.
        assert!(
            !card.contains("subtitle"),
            "the add card carries its command, not an explanatory caption"
        );
        assert!(!card.contains(".text_xs()"));
    }

    /// Providers and route groups share one selection mode and one batch strip,
    /// so a bulk enable or delete spans both lists.
    #[test]
    fn one_batch_strip_acts_on_providers_and_route_groups() {
        const BATCH: &str = include_str!("batch.rs");
        for marker in [
            "enum WorkspaceBatchAction",
            "fn render_workspace_batch_bar(",
            "fn apply_workspace_batch(",
            "fn confirm_workspace_batch_delete(",
            "delete_model_route(",
            "delete_model_provider_profile(",
            "update_model_route(",
            "update_model_provider_profile(",
        ] {
            assert!(BATCH.contains(marker), "batch selection must keep {marker}");
        }
        // The strip is one command surface above both lists, not a control on
        // each card.
        assert!(SIDEBAR.contains("render_workspace_batch_bar("));
        assert!(SIDEBAR.contains("workspace_selecting()"));
        let row = SIDEBAR
            .split_once("fn workspace_nav_row(")
            .map(|(_, tail)| tail)
            .expect("the card's row should remain inspectable");
        assert!(row.contains("checked: Option<bool>"));
        assert!(row.contains("Checkbox::new("));
        assert!(
            row.contains("cx.stop_propagation()"),
            "the checkbox must not also toggle the row"
        );
    }

    /// The Agents that use a record sit on the card's trailing edge, and the
    /// row stops at five marks so it never pushes the name out of its column.
    #[test]
    fn card_agent_logos_trail_the_card_and_stop_at_five() {
        let logos = SIDEBAR
            .split_once("fn workspace_agent_logos(")
            .map(|(_, tail)| tail)
            .expect("the card's Agent logo row should remain inspectable");
        assert!(logos.contains("const LIMIT: usize = 5;"));
        assert!(logos.contains(".take(LIMIT)"));
        assert!(logos.contains("format!(\"+{}\", agents.len() - LIMIT)"));
        assert!(!logos.contains(".w_full()"));

        let row = SIDEBAR
            .split_once("fn workspace_nav_row(")
            .map(|(_, tail)| tail)
            .expect("the card's row should remain inspectable");
        let logos_slot = row
            .find(".children(agent_logos)")
            .expect("the row draws the Agent logos itself");
        let title = row
            .find(".child(title.into())")
            .expect("the row draws its name");
        assert!(
            title < logos_slot,
            "the Agent logos belong after the name, on the card's trailing edge"
        );
        assert!(
            !row.contains(".children(footer"),
            "the card has no line under the name: the logos trail it instead"
        );
    }

    /// A card leads with the bare mark, not a rounded plate around it.
    ///
    /// The plate drew a second outline inside every card and made a list of
    /// records read as a column of buttons. It stays on an identity header,
    /// where it anchors one page instead of repeating on every row.
    #[test]
    fn card_marks_are_shown_without_a_plate() {
        let kit = include_str!("mod.rs");
        let mark = kit
            .split_once("fn ws_icon_mark(")
            .and_then(|(_, tail)| tail.split_once("fn ws_icon_tile("))
            .map(|(body, _)| body)
            .expect("the card's bare mark should remain inspectable");
        assert!(!mark.contains(".rounded("));
        assert!(!mark.contains(".bg("));
        assert!(mark.contains("Icon::default()"));

        let slot = SIDEBAR
            .split_once("fn workspace_card_mark(")
            .and_then(|(_, tail)| tail.split_once("\n}\n"))
            .map(|(body, _)| body)
            .expect("the card's leading slot should remain inspectable");
        assert!(!slot.contains(".rounded("));
        assert!(!slot.contains(".bg("));

        // Each of the column's three cards leads with that bare mark; a
        // Provider row uses the brand mark itself, not its plated variant.
        let gateway = SIDEBAR.find("fn render_workspace_gateway_row(").unwrap();
        let provider = SIDEBAR.find("fn render_workspace_provider_row(").unwrap();
        let route = SIDEBAR.find("fn render_workspace_route_row(").unwrap();
        let rows = &SIDEBAR[gateway..route];
        assert!(rows.contains("ws_icon_mark("));
        assert!(rows.contains("provider_logo_mark("));
        assert!(!rows.contains("ws_icon_tile("));
        assert!(!rows.contains("provider_logo_tile("));
        let route_body = &SIDEBAR[route..SIDEBAR.find("fn workspace_card_mark(").unwrap()];
        assert!(route_body.contains("ws_icon_mark("));
        assert!(!route_body.contains("ws_icon_tile("));
        assert!(provider < route, "the cards stay in the documented order");
    }

    /// A Provider card does not carry a health dot.
    ///
    /// Every card drew a same-sized dot in the health colour, so the column was
    /// a strip of coloured points with no word beside them and no difference
    /// between a healthy Provider and an unchecked one. The verdict belongs on
    /// the detail header, where it is named; the card keeps only the states
    /// that change what the row means at a glance.
    #[test]
    fn provider_cards_do_not_carry_a_health_dot() {
        let row = SIDEBAR
            .split_once("fn render_workspace_provider_row(")
            .and_then(|(_, tail)| tail.split_once("fn render_workspace_route_row("))
            .map(|(body, _)| body)
            .expect("the Provider card should remain inspectable");
        assert!(!row.contains("management-provider-health-"));
        assert!(!row.contains("shared_provider_health_label("));
        assert!(!row.contains(".rounded_full()"));
        // The states the card still has to call out stay: a disabled record
        // says so, and a favourite keeps its star.
        assert!(row.contains("management_locale_text(\"Off\", \"已停用\", \"已停用\")"));
        assert!(row.contains("IconName::StarFill"));
        // The detail header still names the verdict it now owns.
        assert!(PROVIDER.contains("shared_provider_health_label(profile)"));
    }

    /// Every detail view opens with the same identity header and underline
    /// tabs, so the three records read as one page family.
    #[test]
    fn every_detail_view_shares_the_header_and_tabs() {
        for (name, source) in [
            ("provider", PROVIDER),
            ("route group", ROUTE_GROUP),
            ("gateway", GATEWAY),
        ] {
            assert!(
                source.contains("ws_page_header("),
                "the {name} page has the header"
            );
            assert!(
                source.contains("ws_tabs("),
                "the {name} page has underline tabs"
            );
            assert!(
                source.contains("ws_detail_page("),
                "the {name} page pins its header and tabs"
            );
            assert!(
                !source.contains(".segmented()"),
                "the {name} page has no segmented tabs"
            );
        }
        assert!(super::ws_tabs_are_underlined());
    }

    /// The record pages keep their identity header and tabs in place while the
    /// body scrolls, and the pane hands the scroll to them instead of wrapping
    /// the whole page in a second one.
    #[test]
    fn detail_headers_and_tabs_stay_fixed_above_the_scrolling_body() {
        let kit = include_str!("mod.rs");
        let page = kit
            .split_once("fn ws_detail_page(")
            .and_then(|(_, tail)| tail.split_once("\n/// A section card"))
            .map(|(body, _)| body)
            .expect("the shared detail page should remain inspectable");
        let header = page
            .find("flex_none().child(header)")
            .expect("the header must not shrink or scroll");
        let tabs = page
            .find("flex_none().child(tabs)")
            .expect("the tab bar must not shrink or scroll");
        let body = page
            .rfind(".child(body)")
            .expect("the body takes the remaining height");
        assert!(header < tabs && tabs < body);
        // The cards stretch into the body's height, so a card that scrolls
        // inside itself (the records table) has a definite height to measure.
        assert!(
            page.contains(".flex()\n        .flex_col()") || page.contains(".flex().flex_col()")
        );
        assert!(page.contains(".track_scroll("));
        assert!(page.contains(".overflow_y_scroll()"));
        assert!(page.contains(".pinned_scrollbar("));

        let management = include_str!("../../management.rs");
        let main = management
            .split_once("let main = if self.section_body_owns_its_scroll()")
            .and_then(|(_, tail)| tail.split_once("let layout = if wide {"))
            .map(|(body, _)| body)
            .expect("the management pane should remain inspectable");
        assert!(
            main.contains("|| self.provider_workspace_detail_owns_scroll()"),
            "the detail page owns the scroll, not the pane around it"
        );
    }

    /// Agents bind and unbind by clicking their own capsule; nothing on the
    /// list unbinds on a stray click, and the capsule carries the state.
    #[test]
    fn agent_lists_use_capsules_for_binding() {
        let kit = include_str!("mod.rs");
        let list = kit
            .split_once("fn render_workspace_agent_list(")
            .and_then(|(_, tail)| tail.split_once("\n#[cfg(test)]"))
            .map(|(body, _)| body)
            .unwrap();
        assert!(list.contains("management_agent_capsule("));
        assert!(
            !list.contains("Switch::new("),
            "a feature's Agent audience is a row of capsules, not switches"
        );
        assert!(list.contains("toggle(this, toggle_agent.clone(), !bound, window, cx)"));
        // The model-source default is the capsule's own trailing mark: a star
        // inside the pill, not a second control standing beside it.
        assert!(list.contains(".trailing(mark)"));
        assert!(list.contains("agent_capsule_star("));
        assert!(
            !list.contains("entry = entry.child("),
            "the default star belongs inside the capsule, not next to it"
        );
        assert!(PROVIDER.contains("try_unbind_model_source("));
        assert!(ROUTE_GROUP.contains("try_unbind_model_source("));
        // The same audience offers the two all-or-nothing shortcuts, backed by
        // one batch method per source kind.
        assert!(PROVIDER.contains("management_agent_scope_actions("));
        assert!(PROVIDER.contains("set_workspace_provider_agents("));
        assert!(ROUTE_GROUP.contains("management_agent_scope_actions("));
        assert!(ROUTE_GROUP.contains("set_workspace_route_agents("));
    }

    /// The Provider settings form is the edit mode: it loads from the record
    /// on screen and reloads when that record's revision changes.
    #[test]
    fn provider_settings_reload_from_the_record_revision() {
        let form = include_str!("form.rs");
        let form = &form;
        assert!(PROVIDER.contains("self.workspace_edit_revision != Some(profile.revision)"));
        assert!(PROVIDER.contains("self.open_shared_provider_editor(&profile, window, cx)"));
        assert!(PROVIDER.contains("this.save_provider_form(cx)"));
        assert!(form.contains("ProviderEditorScope::Shared"));
        assert!(form.contains("self.provider_form.scope.clone()"));
    }

    /// A saved group edits on its own tabs, like a Provider does, instead of
    /// reopening the authoring page or the Agent dialog over it; the page,
    /// the dialog and the tabs all draw one shared form.
    #[test]
    fn route_groups_edit_on_their_own_tabs() {
        assert!(ROUTE_GROUP.contains("RouteGroupDetailTab::Settings"));
        assert!(ROUTE_GROUP.contains("self.ensure_workspace_route_draft(&row.route, window, cx)"));
        assert!(ROUTE_GROUP.contains("self.workspace_route_edit_revision == Some(route.revision)"));
        assert!(ROUTE_GROUP.contains("management-route-group-enabled"));
        assert!(!ROUTE_GROUP.contains("\"management-route-group-page-edit\""));
        assert!(!ROUTE_GROUP.contains("this.edit_route_group(route_id"));
        let page = ROUTE_GROUP
            .split_once("fn render_workspace_route_group_editor(")
            .map(|(_, tail)| tail)
            .unwrap();
        assert!(page.contains("render_route_group_form(RouteGroupFormScope::Page"));
        let dialog = include_str!("../../management.rs")
            .split_once("    fn render_model_group_editor(")
            .and_then(|(_, tail)| tail.split_once("\n    fn render_route_group_editor("))
            .map(|(body, _)| body)
            .unwrap();
        assert!(dialog.contains("RouteGroupFormScope::Dialog"));
    }

    /// New Provider starts at the preset gallery, and a preset moves the page
    /// to its form.
    #[test]
    fn creating_starts_at_the_gallery() {
        assert!(CREATE.contains("if self.workspace_create_choosing"));
        assert!(CREATE.contains("this.apply_provider_create_preset(&preset_id, window, cx);"));
        assert!(CREATE.contains("this.clear_provider_create_preset(window, cx);"));
        assert!(CREATE.contains("this.save_provider_form(cx)"));
    }

    /// The draft pages open on their title, not on a separate Back row.
    #[test]
    fn authoring_pages_do_not_render_a_top_back_row() {
        let kit = include_str!("mod.rs");
        let page = kit
            .split_once("fn ws_authoring_page(")
            .and_then(|(_, tail)| tail.split_once("\n/// The Agents that use a model source"))
            .map(|(body, _)| body)
            .expect("the shared authoring page should remain inspectable");
        assert!(!page.contains("back"));
        assert!(!page.contains("ArrowLeft"));
        assert!(!CREATE.contains("management-provider-create-close"));
        assert!(!ROUTE_GROUP.contains("management-route-group-page-back"));
    }

    /// The preset gallery is a sectioned catalog. Its category controls reveal
    /// a section and never narrow the library to the selected category.
    #[test]
    fn the_create_gallery_scrolls_to_categories_instead_of_filtering() {
        let gallery = CREATE
            .split_once("fn render_workspace_create_gallery(")
            .and_then(|(_, tail)| tail.split_once("\n    fn render_workspace_create_form("))
            .map(|(body, _)| body)
            .expect("the create gallery should remain inspectable");

        assert!(gallery.contains("provider_picker_preset_sections(&query)"));
        assert!(gallery.contains("provider_source_section("));
        assert!(gallery.contains("anchor_scroll(anchor)"));
        assert!(gallery.contains("anchor.scroll_to(window, cx)"));
        assert!(!gallery.contains("workspace_create_category"));
        assert!(!gallery.contains(".selected(category == active)"));

        // Presets use the bare brand mark at a slightly larger gallery size; only
        // Custom keeps the rounded icon plate.
        assert!(gallery.contains("provider_source_logo(preset, px(38.0), cx)"));
        assert!(gallery.contains("ws_icon_tile(\"icons/vibex/wrench.svg\", px(42.0), None, cx)"));
        assert!(CREATE.contains(".icon(IconName::ArrowLeft)"));

        // Custom is its own row before the categorized catalog.
        let custom = gallery.find("let custom =").unwrap();
        let catalog = gallery.find("let mut catalog =").unwrap();
        assert!(custom < catalog);
        assert!(gallery.contains(".child(custom)\n                .child(catalog)"));
    }

    /// A user-defined template is the only kind of preset the gallery lets a
    /// reader remove, and it says where it lives.
    #[test]
    fn only_user_defined_templates_are_removable() {
        let gallery = CREATE
            .split_once("fn render_workspace_create_gallery(")
            .and_then(|(_, tail)| tail.split_once("\n    fn render_workspace_create_form("))
            .map(|(body, _)| body)
            .expect("the create gallery should remain inspectable");
        assert!(gallery.contains("if preset.is_user_defined() {"));
        assert!(gallery.contains("confirm_dismiss_user_preset(removable.clone(), window, cx)"));
        // A shipped preset's tile still goes through the same create path.
        assert!(gallery.contains("this.apply_provider_create_preset(&preset_id, window, cx);"));
        assert!(
            !gallery.contains("confirm_dismiss_user_preset(preset.clone()"),
            "only the branch that saw a template may offer its removal"
        );

        assert!(
            gallery.contains("management-provider-create-restore-templates"),
            "the removed templates have a way back from the library that lost them"
        );

        let rows = include_str!("../../management.rs");
        let tile = rows
            .split_once("fn provider_source_tile(")
            .and_then(|(_, tail)| {
                tail.split_once("\n/// One preset's logo, drawn at its own colours")
            })
            .map(|(body, _)| body)
            .expect("the source row should remain inspectable");
        assert!(tile.contains("preset.is_user_defined().then(|| preset.clone())"));
        assert!(tile.contains("confirm_dismiss_user_preset"));
        assert!(tile.contains("cx.stop_propagation()"));
    }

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

        // The overview must render that label, not the raw model id it parses.
        assert!(GATEWAY.contains("self.workspace_served_model_label(&model.model_id)"));
        assert!(!GATEWAY.contains("push(model.model_id.clone())"));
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
}
