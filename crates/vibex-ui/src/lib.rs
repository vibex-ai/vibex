#![forbid(unsafe_code)]

pub mod agent;
pub mod artifact_review;
pub mod async_state;
pub mod bot;
pub mod bot_avatar;
pub mod component_model;
#[cfg(feature = "gpui-component")]
pub mod component_palette;
pub mod controller;
pub mod error_copy;
pub mod file_preview;
pub mod files;
pub mod forge;
mod generated_tokens;
pub mod git;
pub mod icon_hover;
pub mod inline_token;
pub use vibex_core::file_uri::{
    decode_file_uri_or_path, decode_file_uri_or_str, is_file_uri, local_path_from_file_uri,
    local_path_string_from_file_uri,
};
pub use vibex_locale::{locale, locale_copy};
pub mod management;
pub mod markdown;
pub mod permission_copy;
pub mod readiness;
pub mod reply_cards;
pub mod shell;
pub mod team;
pub mod terminal;
pub mod theme_catalog;
pub mod theme_files;
pub mod timeline;
pub mod tool_detail;
pub mod ui_surface;
#[cfg(feature = "gpui-component")]
pub mod wallpaper;
pub mod whats_new;
pub mod workflow;
pub mod workflow_flowchart;

pub use agent::*;
pub use artifact_review::*;
pub use async_state::*;
pub use bot::*;
pub use component_model::*;
#[cfg(feature = "gpui-component")]
pub use component_palette::*;
pub use controller::*;
pub use file_preview::*;
pub use files::*;
pub use forge::*;
pub use generated_tokens::*;
pub use git::*;
pub use management::*;
pub use readiness::*;
pub use reply_cards::*;
pub use shell::*;
pub use team::*;
pub use terminal::*;
pub use theme_catalog::*;
pub use theme_files::*;
pub use ui_surface::*;
#[cfg(feature = "gpui-component")]
pub use wallpaper::*;
pub use whats_new::*;
pub use workflow::*;
pub use workflow_flowchart::*;

/// Canonical structured source used to generate the shared Rust token constants.
pub const TOKEN_SOURCE_JSON: &str = include_str!("../theme/tokens.json");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_source_is_platform_neutral_and_complete() {
        assert_eq!(TOKEN_SCHEMA_VERSION, "vibex-design-tokens.v2");
        assert_eq!(TOKEN_PRODUCT_VISUAL_SOURCE, "apps/desktop");
        assert_eq!(TOKEN_SOURCE_PATH, "crates/vibex-ui/theme/tokens.json");
        assert_eq!(TOKEN_SOURCE_SHA256.len(), 64);
        assert!(THEMES.len() >= 2);
        for theme in THEMES {
            assert!(theme.tokens.len() >= 40, "{} is incomplete", theme.id);
            assert!(
                !theme.highlight_json.is_empty(),
                "{} has no syntax",
                theme.id
            );
        }
    }

    #[test]
    fn metrics_keep_the_frozen_desktop_defaults() {
        assert_eq!(INTERFACE_TYPOGRAPHY.family, "Inter Variable");
        assert_eq!(INTERFACE_TYPOGRAPHY.size_px, 16.0);
        assert_eq!(CODE_TYPOGRAPHY.family, "platform_monospace");
        assert_eq!(CODE_TYPOGRAPHY.size_px, 13.0);
        assert_eq!(RADII.control_px, 6.0);
        assert_eq!(RADII.large_px, 8.0);
        assert_eq!(
            SPACING_PX,
            &[2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 24.0, 32.0]
        );
        assert_eq!(BORDERS.default_px, 1.0);
        assert_eq!(BORDERS.focus_px, 2.0);
        assert_eq!(
            SHADOWS_ENABLED,
            TOKEN_SOURCE_JSON.contains("\"enabled\": true")
        );
    }
}
