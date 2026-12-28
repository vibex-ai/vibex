//! Loading-placeholder kit.
//!
//! `gpui_component::skeleton::Skeleton` supplies the animated block; this module
//! owns the geometry policy around it so a placeholder occupies the same space
//! as the content it stands in for. Call sites pass the row height the real list
//! already uses — `FILE_ROW_HEIGHT`, `diff_row_height()`,
//! `USAGE_TABLE_ROW_HEIGHT`, `MANAGEMENT_PROVIDER_ROW_HEIGHT`, ... — so the
//! placeholder and the content cannot drift apart.
//!
//! A skeleton belongs on a first load only: the product spec requires a refresh
//! to keep its previous content on screen
//! (`docs/specs/surfaces/desktop-state.md`), so every gate is
//! `loading && collection.is_empty()`. [`tests`] pins those gates.
//!
//! Reduced motion needs no handling here. gpui snaps a repeating
//! `with_animation` to its start state, which leaves the block at full opacity
//! and schedules no frames (`motion.rs`).

use gpui::{App, Styled as _, px, relative};
use gpui_component::{ActiveTheme as _, skeleton::Skeleton};

/// A placeholder block. `width` is a fraction of the container, so the block
/// keeps its proportion when the pane is resized.
pub fn skeleton_bar(height: f32, width: f32, cx: &App) -> Skeleton {
    Skeleton::new()
        .w(relative(width.clamp(0.05, 1.0)))
        .h(px(height))
        .rounded(cx.theme().radius)
}

#[cfg(test)]
mod tests {
    /// A placeholder must never replace content that is already on screen, so
    /// each call site is pinned to the gate that guarantees an empty first load
    /// rather than leaving it to review.
    #[test]
    fn placeholders_are_gated_on_an_empty_first_load() {
        let app = crate::app::app_source();
        // Global search indexes sessions in the background; the placeholder
        // stands in only while there are no matching sections to show yet.
        let topbar_search =
            include_str!("../../../crates/vibex-topbar-ui/src/search.rs").replace('\r', "");
        assert!(topbar_search.contains(
            "if filtered_sections.is_empty() {\n            if snap.index_loading {\n                return render_search_skeleton(theme).into_element();"
        ));
        assert!(app.contains("skeleton_conversation(content_max_width, strings, cx)"));
        assert!(app.contains("if self.agent_loading {"));
        assert!(app.contains("loading && rows.is_empty()"));

        let management_agents =
            include_str!("../../../crates/vibex-management-ui/src/agents/mod.rs");
        assert!(
            management_agents
                .contains("if agents_for_grid.loading && agents_for_grid.items.is_empty() {")
        );
        assert!(management_agents.contains("render_agents_grid_skeleton("));
        assert!(management_agents.contains("if agents.loading && !agents.details_ready {"));
        assert!(management_agents.contains("render_agent_detail_skeleton("));

        let management_mcp = include_str!("../../../crates/vibex-management-ui/src/mcp/mod.rs");
        assert!(management_mcp.contains("if mcp.loading && mcp.servers.is_empty() {"));
        assert!(management_mcp.contains("card_grid(skeletons, columns, 16.0)"));

        let management_skills =
            include_str!("../../../crates/vibex-management-ui/src/skills/mod.rs");
        assert!(management_skills.contains("if skills.loading && skills.skills.is_empty() {"));
        assert!(management_skills.contains("card_grid(skeletons, columns, 16.0)"));

        let management_prompts =
            include_str!("../../../crates/vibex-management-ui/src/prompts/mod.rs");
        assert!(management_prompts.contains("if prompts.loading && prompts.prompts.is_empty() {"));
        assert!(management_prompts.contains("card_grid(skeletons, columns, 16.0)"));

        let code_workbench = include_str!("code_workbench.rs");
        assert!(code_workbench.contains("item_count == 0 && loading"));
        assert!(code_workbench.contains("skeleton_git_history(cx)"));
        assert!(code_workbench.contains("skeleton_file_tree(cx)"));
    }
}
