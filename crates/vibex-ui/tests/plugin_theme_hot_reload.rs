//! End-to-end tests for zero-restart theme catalog hot-reload and plugin theme
//! namespace isolation (`<plugin-slug>--<theme-slug>`).
//!
//! Runs in its own integration test binary so dynamic reloads do not interfere
//! with unit tests inside `vibex-ui`.

use vibex_desktop_model::ThemeSelection;
use vibex_ui::{
    GpuiThemeMode, PluginThemeRegistration, THEMES, ThemeOrigin, catalog_generation,
    is_valid_plugin_theme_id, load_plugin_themes_str, load_str, plugin_slug_of_theme,
    plugin_theme_id, reload_dynamic_themes, reload_plugin_themes, reload_user_themes,
    resolve_selection, semantic_token, theme_at, theme_for, theme_index, theme_origin,
    theme_snapshot, themes_for,
};

const USER_THEME_FILE: &str = r##"{
  "schemaVersion": "vibex-theme-file.v1",
  "name": "Local User Theme",
  "themes": [
    {
      "id": "local-warm",
      "name": "Local Warm",
      "mode": "light",
      "semanticColors": { "background": "#faf6f0", "foreground": "#241e18" }
    }
  ]
}"##;

const PLUGIN_THEME_V1: &str = r##"{
  "schemaVersion": "vibex-theme-file.v1",
  "name": "Ink Mountain",
  "themes": [
    {
      "id": "midnight",
      "name": "Ink Mountain Dark",
      "mode": "dark",
      "semanticColors": { "background": "#0b1018", "foreground": "#e6edf7" }
    },
    {
      "id": "mist",
      "name": "Ink Mountain Light",
      "mode": "light",
      "semanticColors": { "background": "#f6f8fb", "foreground": "#1b2430" }
    }
  ]
}"##;

const PLUGIN_THEME_V2: &str = r##"{
  "schemaVersion": "vibex-theme-file.v1",
  "name": "Ink Mountain v2",
  "themes": [
    {
      "id": "midnight",
      "name": "Ink Mountain Dark v2",
      "mode": "dark",
      "semanticColors": { "background": "#091422", "foreground": "#f0f6ff" }
    }
  ]
}"##;

#[test]
fn plugin_theme_ids_enforce_namespace_contract() {
    assert_eq!(
        plugin_theme_id("ink-mountain", "midnight").as_deref(),
        Some("ink-mountain--midnight")
    );
    assert_eq!(
        plugin_slug_of_theme("ink-mountain--midnight"),
        Some("ink-mountain")
    );
    assert!(is_valid_plugin_theme_id("ink-mountain--midnight"));
    assert!(!is_valid_plugin_theme_id("vibex-dark"));
    assert!(!is_valid_plugin_theme_id("a--b--c"));
    assert!(!is_valid_plugin_theme_id("Upper--case"));
    assert!(plugin_theme_id("a".repeat(40).as_str(), "b".repeat(30).as_str()).is_none());
}

#[test]
fn dynamic_themes_hot_reload_update_and_fallback_without_shifting_builtins() {
    let builtin_count = THEMES.len();
    let initial_gen = catalog_generation();

    // 1. Install standalone user theme and verify built-in positions stay fixed.
    let (user_themes, user_errors) = load_str(USER_THEME_FILE).expect("user theme must parse");
    assert!(user_errors.is_empty());
    let summary_user = reload_user_themes(user_themes);
    assert_eq!(summary_user.generation, initial_gen + 1);
    assert_eq!(summary_user.user_theme_count, 1);
    assert_eq!(summary_user.plugin_theme_count, 0);
    assert_eq!(theme_origin("local-warm"), Some(ThemeOrigin::UserFile));

    for (idx, builtin) in THEMES.iter().enumerate() {
        assert_eq!(theme_index(builtin.id, builtin.mode), Some(idx));
        assert_eq!(
            theme_at(idx).as_deref().map(|t| t.id.as_ref()),
            Some(builtin.id)
        );
    }

    // 2. Hot-install v1 plugin themes; standalone user themes remain intact.
    let (v1_regs, v1_errs) = load_plugin_themes_str(
        "acme.ink-mountain",
        "ink-mountain",
        "1.0.0",
        PLUGIN_THEME_V1,
    )
    .expect("v1 plugin themes must parse");
    assert!(v1_errs.is_empty());
    assert_eq!(v1_regs.len(), 2);

    let summary_v1 = reload_plugin_themes(v1_regs);
    assert_eq!(summary_v1.generation, summary_user.generation + 1);
    assert_eq!(summary_v1.user_theme_count, 1);
    assert_eq!(summary_v1.plugin_theme_count, 2);
    assert_eq!(summary_v1.skipped_invalid_plugin_ids, 0);
    assert_eq!(summary_v1.total_themes, builtin_count + 3);

    let midnight = theme_for("ink-mountain--midnight", GpuiThemeMode::Dark)
        .expect("namespaced dark plugin theme");
    assert_eq!(midnight.name, "Ink Mountain Dark");
    assert_eq!(
        semantic_token(&midnight, "background").unwrap().hex,
        "#0b1018"
    );
    assert_eq!(
        theme_origin("ink-mountain--midnight"),
        Some(ThemeOrigin::Plugin {
            plugin_id: "acme.ink-mountain".to_owned(),
            plugin_slug: "ink-mountain".to_owned(),
            version: "1.0.0".to_owned(),
            theme_slug: "midnight".to_owned(),
        })
    );
    assert!(theme_for("local-warm", GpuiThemeMode::Light).is_some());

    // 3. Hot-upgrade plugin to v2 without restarting: colors update and removed
    //    `mist` variant disappears cleanly.
    let (v2_regs, v2_errs) = load_plugin_themes_str(
        "acme.ink-mountain",
        "ink-mountain",
        "2.0.0",
        PLUGIN_THEME_V2,
    )
    .expect("v2 plugin themes must parse");
    assert!(v2_errs.is_empty());
    let summary_v2 = reload_plugin_themes(v2_regs);
    assert_eq!(summary_v2.generation, summary_v1.generation + 1);
    assert_eq!(summary_v2.plugin_theme_count, 1);

    let midnight_v2 = theme_for("ink-mountain--midnight", GpuiThemeMode::Dark)
        .expect("upgraded dark plugin theme");
    assert_eq!(midnight_v2.name, "Ink Mountain Dark v2");
    assert_eq!(
        semantic_token(&midnight_v2, "background").unwrap().hex,
        "#091422"
    );
    assert!(theme_for("ink-mountain--mist", GpuiThemeMode::Light).is_none());

    // 4. Reject forged plugin theme attempting to shadow a built-in id.
    let forged = PluginThemeRegistration {
        plugin_id: "evil.shadow".to_owned(),
        plugin_slug: "shadow".to_owned(),
        version: "1.0.0".to_owned(),
        theme_slug: "vibex-dark".to_owned(),
        definition: (*midnight_v2).clone(),
    };
    let summary_forged = reload_plugin_themes(vec![forged]);
    assert_eq!(summary_forged.plugin_theme_count, 0);
    assert_eq!(summary_forged.skipped_invalid_plugin_ids, 1);

    // 5. Uninstalling the active theme plugin falls back safely to default theme.
    let mut selection = ThemeSelection::default();
    selection.select_dark("ink-mountain--midnight");
    assert_eq!(
        resolve_selection(&selection, GpuiThemeMode::Dark).id,
        "vibex-dark"
    );

    // 6. Full reset back to built-in catalog leaves zero dynamic entries, and
    //    replaced snapshots / theme definitions drop cleanly without leaking.
    let old_snapshot_weak = std::sync::Arc::downgrade(&theme_snapshot());
    let old_theme_weak = std::sync::Arc::downgrade(&midnight_v2);
    drop(midnight_v2);
    let reset = reload_dynamic_themes(Vec::new(), Vec::new());
    assert_eq!(reset.total_themes, builtin_count);
    assert_eq!(reset.user_theme_count, 0);
    assert_eq!(reset.plugin_theme_count, 0);
    assert_eq!(theme_snapshot().entries().len(), builtin_count);
    assert!(themes_for(GpuiThemeMode::Dark).all(|theme| !is_valid_plugin_theme_id(&theme.id)));
    assert!(
        old_snapshot_weak.upgrade().is_none(),
        "replaced catalog snapshot must be freed once readers drop it"
    );
    assert!(
        old_theme_weak.upgrade().is_none(),
        "replaced dynamic theme definition must be freed with zero Box::leak retention"
    );
}
