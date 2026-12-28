//! Test-only helper that exposes the combined `app` module source for
//! source-anchor regression tests written against the former monolithic
//! `app.rs`.

use std::sync::OnceLock;

pub(crate) fn app_source() -> &'static str {
    static SOURCE: OnceLock<String> = OnceLock::new();
    SOURCE.get_or_init(|| {
        let app_root = include_str!("../app.rs");
        let (app_header_raw, sv_and_wb) = app_root
            .split_once("pub struct SessionView {")
            .expect("app.rs contains SessionView");
        let app_header = app_header_raw
            .split_once("\n#[cfg(test)]\n")
            .map_or(app_header_raw, |(head, _)| head);
        let (sv_body, wb_body) = sv_and_wb
            .split_once("pub struct VibexWorkbench {")
            .expect("app.rs contains VibexWorkbench");
        let timeline_model = include_str!("timeline_model.rs");
        let (tm_before, tm_impl_sv) = timeline_model
            .split_once("\nimpl SessionView {")
            .expect("timeline_model.rs contains impl SessionView");
        let pane_and_workbench = include_str!("pane_and_workbench_types.rs");
        let (pwt_before, pwt_impl_wb) = pane_and_workbench
            .split_once("\nimpl VibexWorkbench {")
            .expect("pane_and_workbench_types.rs contains impl VibexWorkbench");

        let mut combined = String::with_capacity(app_root.len() + 6 * 1024 * 1024);
        for part in [
            app_header,
            include_str!("types_and_constants.rs"),
            tm_before,
            "pub struct SessionView {",
            sv_body,
            "\nimpl SessionView {",
            tm_impl_sv,
            include_str!("timeline_layout.rs"),
            pwt_before,
            "pub struct VibexWorkbench {",
            wb_body,
            "\nimpl VibexWorkbench {",
            pwt_impl_wb,
            include_str!("workbench_init.rs"),
            include_str!("sidebar_org.rs"),
            include_str!("remote_provisioning.rs"),
            include_str!("remote_events_and_catalog.rs"),
            include_str!("delegation_and_stall.rs"),
            include_str!("timeline_surface_state.rs"),
            include_str!("composer_actions.rs"),
            include_str!("new_session_actions.rs"),
            include_str!("session_archive_and_theme.rs"),
            include_str!("sidebar_render.rs"),
            include_str!("new_session_render.rs"),
            include_str!("composer_render.rs"),
            include_str!("timeline_render.rs"),
            include_str!("session_terminal.rs"),
            include_str!("helpers_layout_composer.rs"),
            include_str!("foundation_settings.rs"),
        ] {
            combined.push_str(part);
            combined.push('\n');
        }
        combined.push_str("#[cfg(test)]\nmod tests {\n}\n");
        combined.replace("pub(in crate::app) ", "")
    })
}
