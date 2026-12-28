//! Test-only helper that exposes the combined `app` module source for
//! source-anchor regression tests written against the former monolithic
//! `app.rs`.

use std::sync::OnceLock;

pub(crate) fn app_source() -> &'static str {
    static SOURCE: OnceLock<String> = OnceLock::new();
    SOURCE.get_or_init(|| {
        let raw = concat!(
            include_str!("../app.rs"),
            "\n",
            include_str!("types_and_constants.rs"),
            "\n",
            include_str!("timeline_model.rs"),
            "\n",
            include_str!("timeline_layout.rs"),
            "\n",
            include_str!("pane_and_workbench_types.rs"),
            "\n",
            include_str!("workbench_init.rs"),
            "\n",
            include_str!("sidebar_org.rs"),
            "\n",
            include_str!("remote_provisioning.rs"),
            "\n",
            include_str!("remote_events_and_catalog.rs"),
            "\n",
            include_str!("delegation_and_stall.rs"),
            "\n",
            include_str!("timeline_surface_state.rs"),
            "\n",
            include_str!("composer_actions.rs"),
            "\n",
            include_str!("new_session_actions.rs"),
            "\n",
            include_str!("session_archive_and_theme.rs"),
            "\n",
            include_str!("sidebar_render.rs"),
            "\n",
            include_str!("new_session_render.rs"),
            "\n",
            include_str!("composer_render.rs"),
            "\n",
            include_str!("timeline_render.rs"),
            "\n",
            include_str!("session_terminal.rs"),
            "\n",
            include_str!("helpers_layout_composer.rs"),
            "\n",
            include_str!("foundation_settings.rs"),
        );
        raw.replace("pub(in crate::app) ", "")
    })
}
