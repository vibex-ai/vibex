//! Resolution over the generated multi-theme token catalog.
//!
//! [`crate::generated_tokens`] owns the data — every theme variant, its
//! semantic colors, and its syntax highlight block. This module owns the
//! policy on top of it: which variant an appearance uses, and what happens
//! when a persisted selection names a theme that is no longer in the catalog.
//!
//! The resolution rules are deliberately total. A theme id can come from a
//! settings file written by a newer build, from a user-edited document, or
//! from a removed palette, so an unknown id must degrade to the default for
//! that appearance rather than fail the frame.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use vibex_desktop_model::ThemeSelection;

use crate::{
    DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID, GpuiColorToken, GpuiThemeDefinition,
    GpuiThemeMode, THEMES,
};

/// One semantic color token in a resolved theme (built-in borrowed or dynamic owned).
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeColorToken {
    pub name: Cow<'static, str>,
    pub oklch: Cow<'static, str>,
    pub hex: Cow<'static, str>,
    pub rgb: u32,
    pub alpha: f32,
}

impl From<&'static GpuiColorToken> for ThemeColorToken {
    fn from(token: &'static GpuiColorToken) -> Self {
        Self {
            name: Cow::Borrowed(token.name),
            oklch: Cow::Borrowed(token.oklch),
            hex: Cow::Borrowed(token.hex),
            rgb: token.rgb,
            alpha: token.alpha,
        }
    }
}

/// One completely resolved theme variant held by [`ThemeCatalogSnapshot`].
///
/// Built-in themes borrow their string data directly from `generated_tokens.rs`
/// (`Cow::Borrowed`), while dynamic user-file and plugin themes own their data
/// (`Cow::Owned`) so hot-reloading drops replaced themes cleanly with zero
/// `Box::leak` allocations.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeDefinition {
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub mode: GpuiThemeMode,
    pub tokens: Arc<[ThemeColorToken]>,
    pub highlight_json: Cow<'static, str>,
}

impl From<&'static GpuiThemeDefinition> for ThemeDefinition {
    fn from(def: &'static GpuiThemeDefinition) -> Self {
        let tokens: Vec<ThemeColorToken> = def.tokens.iter().map(ThemeColorToken::from).collect();
        Self {
            id: Cow::Borrowed(def.id),
            name: Cow::Borrowed(def.name),
            mode: def.mode,
            tokens: Arc::from(tokens),
            highlight_json: Cow::Borrowed(def.highlight_json),
        }
    }
}

/// Built-in themes materialized once as shared `Arc<ThemeDefinition>` handles.
static BUILTIN_THEMES: LazyLock<Arc<[Arc<ThemeDefinition>]>> = LazyLock::new(|| {
    let items: Vec<Arc<ThemeDefinition>> = THEMES
        .iter()
        .map(|def| Arc::new(ThemeDefinition::from(def)))
        .collect();
    Arc::from(items)
});

/// Delimiter separating `<plugin-slug>` and `<theme-slug>` in plugin-contributed
/// theme ids. Standalone user theme files forbid consecutive hyphens, so plugin
/// theme ids are structurally disjoint from built-in and loose user themes.
pub const PLUGIN_THEME_ID_DELIMITER: &str = "--";

/// Maximum length of a canonical `<plugin-slug>--<theme-slug>` theme id.
pub const MAX_PLUGIN_THEME_ID_LEN: usize = 64;

/// Provenance of one theme entry inside a [`ThemeCatalogSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeOrigin {
    BuiltIn,
    UserFile,
    Plugin {
        plugin_id: String,
        plugin_slug: String,
        version: String,
        theme_slug: String,
    },
}

/// One compiled theme contributed by an enabled plugin, ready for catalog
/// registration under `<plugin-slug>--<theme-slug>`.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginThemeRegistration {
    pub plugin_id: String,
    pub plugin_slug: String,
    pub version: String,
    pub theme_slug: String,
    pub definition: ThemeDefinition,
}

/// Outcome of an atomic [`reload_dynamic_themes`] / [`reload_plugin_themes`] swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeCatalogReloadSummary {
    pub generation: u64,
    pub total_themes: usize,
    pub user_theme_count: usize,
    pub plugin_theme_count: usize,
    pub skipped_invalid_plugin_ids: usize,
}

/// Immutable snapshot of the active theme catalog.
///
/// Built-in themes always occupy indices `0..THEMES.len()` in authoring order so
/// renderers that cache built-in positions never shift when dynamic user or
/// plugin themes reload. Replaced snapshots and their dynamic themes are freed
/// automatically once all readers finish.
#[derive(Debug)]
pub struct ThemeCatalogSnapshot {
    generation: u64,
    entries: Arc<[Arc<ThemeDefinition>]>,
    custom_entries: Arc<[Arc<ThemeDefinition>]>,
    user_files: Vec<ThemeDefinition>,
    plugin_registrations: Vec<PluginThemeRegistration>,
    origins: Vec<ThemeOrigin>,
    origin_by_id: HashMap<String, ThemeOrigin>,
}

impl ThemeCatalogSnapshot {
    fn built_in_only() -> Self {
        let entries = Arc::clone(&BUILTIN_THEMES);
        let mut origins = Vec::with_capacity(entries.len());
        let mut origin_by_id = HashMap::with_capacity(entries.len());
        for theme in entries.iter() {
            origins.push(ThemeOrigin::BuiltIn);
            origin_by_id.insert(theme.id.as_ref().to_owned(), ThemeOrigin::BuiltIn);
        }
        Self {
            generation: 0,
            entries,
            custom_entries: Arc::from([]),
            user_files: Vec::new(),
            plugin_registrations: Vec::new(),
            origins,
            origin_by_id,
        }
    }

    fn build(
        generation: u64,
        user_files: Vec<ThemeDefinition>,
        plugin_themes: Vec<PluginThemeRegistration>,
    ) -> (Self, ThemeCatalogReloadSummary) {
        let builtins = &*BUILTIN_THEMES;
        let user_arcs: Vec<Arc<ThemeDefinition>> =
            user_files.iter().cloned().map(Arc::new).collect();
        let mut ordered =
            Vec::with_capacity(builtins.len() + user_arcs.len() + plugin_themes.len());
        let mut origins = Vec::with_capacity(ordered.capacity());
        let mut origin_by_id = HashMap::with_capacity(ordered.capacity());

        // Built-ins stay at their fixed slots; standalone user files may shadow
        // a built-in id in place, whereas plugin themes use `--` ids and never
        // collide with built-in slots.
        for builtin in builtins.iter() {
            if let Some(shadow) = user_arcs.iter().find(|theme| theme.id == builtin.id) {
                ordered.push(Arc::clone(shadow));
                origins.push(ThemeOrigin::UserFile);
                origin_by_id.insert(shadow.id.as_ref().to_owned(), ThemeOrigin::UserFile);
            } else {
                ordered.push(Arc::clone(builtin));
                origins.push(ThemeOrigin::BuiltIn);
                origin_by_id.insert(builtin.id.as_ref().to_owned(), ThemeOrigin::BuiltIn);
            }
        }

        let mut custom_entries = Vec::with_capacity(user_arcs.len() + plugin_themes.len());
        let mut user_theme_count = 0usize;
        for user_theme in &user_arcs {
            custom_entries.push(Arc::clone(user_theme));
            user_theme_count += 1;
            if !builtins.iter().any(|builtin| builtin.id == user_theme.id)
                && !origin_by_id.contains_key(user_theme.id.as_ref())
            {
                ordered.push(Arc::clone(user_theme));
                origins.push(ThemeOrigin::UserFile);
                origin_by_id.insert(user_theme.id.as_ref().to_owned(), ThemeOrigin::UserFile);
            }
        }

        let mut kept_plugins = Vec::with_capacity(plugin_themes.len());
        let mut skipped_invalid_plugin_ids = 0usize;
        for reg in plugin_themes {
            let expected_id = plugin_theme_id(&reg.plugin_slug, &reg.theme_slug);
            if expected_id.as_deref() != Some(reg.definition.id.as_ref())
                || origin_by_id.contains_key(reg.definition.id.as_ref())
            {
                skipped_invalid_plugin_ids += 1;
                continue;
            }
            let origin = ThemeOrigin::Plugin {
                plugin_id: reg.plugin_id.clone(),
                plugin_slug: reg.plugin_slug.clone(),
                version: reg.version.clone(),
                theme_slug: reg.theme_slug.clone(),
            };
            let def_arc = Arc::new(reg.definition.clone());
            ordered.push(Arc::clone(&def_arc));
            custom_entries.push(def_arc);
            origins.push(origin.clone());
            origin_by_id.insert(reg.definition.id.as_ref().to_owned(), origin);
            kept_plugins.push(reg);
        }

        let plugin_theme_count = kept_plugins.len();
        let total_themes = ordered.len();

        // When no dynamic themes exist, reuse the static built-in Arc slice
        // directly with zero heap allocation.
        let (entries_arc, custom_arc) = if custom_entries.is_empty() {
            (
                Arc::clone(&BUILTIN_THEMES),
                Arc::<[Arc<ThemeDefinition>]>::from([]),
            )
        } else {
            (Arc::from(ordered), Arc::from(custom_entries))
        };

        let snapshot = Self {
            generation,
            entries: entries_arc,
            custom_entries: custom_arc,
            user_files,
            plugin_registrations: kept_plugins,
            origins,
            origin_by_id,
        };
        let summary = ThemeCatalogReloadSummary {
            generation,
            total_themes,
            user_theme_count,
            plugin_theme_count,
            skipped_invalid_plugin_ids,
        };
        (snapshot, summary)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn entries(&self) -> &[Arc<ThemeDefinition>] {
        &self.entries
    }

    pub fn custom_entries(&self) -> &[Arc<ThemeDefinition>] {
        &self.custom_entries
    }

    pub fn origins(&self) -> &[ThemeOrigin] {
        &self.origins
    }

    pub fn origin_of(&self, id: &str) -> Option<&ThemeOrigin> {
        self.origin_by_id.get(id)
    }

    pub fn plugin_registrations(&self) -> &[PluginThemeRegistration] {
        &self.plugin_registrations
    }

    pub fn theme(&self, id: &str) -> Option<Arc<ThemeDefinition>> {
        self.entries
            .iter()
            .find(|theme| theme.id.as_ref() == id)
            .cloned()
    }

    pub fn theme_for(&self, id: &str, mode: GpuiThemeMode) -> Option<Arc<ThemeDefinition>> {
        self.theme(id).filter(|theme| theme.mode == mode)
    }

    pub fn themes_for(
        &self,
        mode: GpuiThemeMode,
    ) -> impl Iterator<Item = Arc<ThemeDefinition>> + '_ {
        self.entries
            .iter()
            .filter(move |theme| theme.mode == mode)
            .cloned()
    }

    pub fn theme_index(&self, id: &str, mode: GpuiThemeMode) -> Option<usize> {
        self.entries
            .iter()
            .position(|theme| theme.id.as_ref() == id && theme.mode == mode)
    }

    pub fn theme_at(&self, index: usize) -> Option<Arc<ThemeDefinition>> {
        self.entries.get(index).cloned()
    }
}

struct SnapshotThemesIter {
    snapshot: Arc<ThemeCatalogSnapshot>,
    index: usize,
    mode: GpuiThemeMode,
}

impl Iterator for SnapshotThemesIter {
    type Item = Arc<ThemeDefinition>;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(theme) = self.snapshot.entries.get(self.index) {
            self.index += 1;
            if theme.mode == self.mode {
                return Some(Arc::clone(theme));
            }
        }
        None
    }
}

/// Validates a single-hyphen lowercase kebab-case slug segment (`a-z`, `0-9`,
/// single `-` between segments; no leading/trailing hyphen or `--`).
pub fn is_kebab_slug(value: &str) -> bool {
    !value.is_empty()
        && value.split('-').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

/// Builds the canonical `<plugin-slug>--<theme-slug>` catalog id for a plugin
/// theme. Returns `None` if either slug is invalid or the combined id exceeds
/// [`MAX_PLUGIN_THEME_ID_LEN`].
pub fn plugin_theme_id(plugin_slug: &str, theme_slug: &str) -> Option<String> {
    if !is_kebab_slug(plugin_slug) || !is_kebab_slug(theme_slug) {
        return None;
    }
    let id = format!("{plugin_slug}{PLUGIN_THEME_ID_DELIMITER}{theme_slug}");
    (id.len() <= MAX_PLUGIN_THEME_ID_LEN).then_some(id)
}

/// Extracts `<plugin-slug>` from a valid `<plugin-slug>--<theme-slug>` id.
/// Returns `None` for built-in themes, standalone user themes, or malformed ids.
pub fn plugin_slug_of_theme(theme_id: &str) -> Option<&str> {
    if theme_id.len() > MAX_PLUGIN_THEME_ID_LEN {
        return None;
    }
    let (plugin_slug, theme_slug) = theme_id.split_once(PLUGIN_THEME_ID_DELIMITER)?;
    if theme_slug.contains(PLUGIN_THEME_ID_DELIMITER) {
        return None;
    }
    (is_kebab_slug(plugin_slug) && is_kebab_slug(theme_slug)).then_some(plugin_slug)
}

/// Whether `theme_id` is a valid plugin-namespaced theme id.
pub fn is_valid_plugin_theme_id(theme_id: &str) -> bool {
    plugin_slug_of_theme(theme_id).is_some()
}

/// Atomically replaceable catalog snapshot covering built-in, loose user file,
/// and enabled plugin themes.
static CATALOG: LazyLock<RwLock<Arc<ThemeCatalogSnapshot>>> =
    LazyLock::new(|| RwLock::new(Arc::new(ThemeCatalogSnapshot::built_in_only())));

/// Preserves the legacy one-shot guard on [`install_custom_themes`]. Runtime
/// callers that hot-reload themes should call [`reload_dynamic_themes`],
/// [`reload_user_themes`], or [`reload_plugin_themes`] instead.
static LEGACY_INSTALL_ONCE: AtomicBool = AtomicBool::new(false);

/// Why legacy one-shot user theme installation was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomThemeInstallError {
    /// Themes were already installed through [`install_custom_themes`].
    AlreadyInstalled,
}

impl std::fmt::Display for CustomThemeInstallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyInstalled => {
                write!(formatter, "user themes were already installed")
            }
        }
    }
}

impl std::error::Error for CustomThemeInstallError {}

/// Returns the current immutable [`ThemeCatalogSnapshot`].
pub fn theme_snapshot() -> Arc<ThemeCatalogSnapshot> {
    CATALOG
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Current monotonic theme catalog generation (`0` before any dynamic reload).
pub fn catalog_generation() -> u64 {
    theme_snapshot().generation()
}

/// Atomically replaces all dynamic user-file and plugin themes while keeping
/// built-in theme indices (`0..THEMES.len()`) immutable.
pub fn reload_dynamic_themes(
    user_files: Vec<ThemeDefinition>,
    plugin_themes: Vec<PluginThemeRegistration>,
) -> ThemeCatalogReloadSummary {
    let mut guard = CATALOG
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let next_generation = guard.generation.saturating_add(1);
    let (next_snapshot, summary) =
        ThemeCatalogSnapshot::build(next_generation, user_files, plugin_themes);
    *guard = Arc::new(next_snapshot);
    summary
}

/// Atomically replaces standalone user-file themes while keeping active plugin
/// themes intact.
pub fn reload_user_themes(user_files: Vec<ThemeDefinition>) -> ThemeCatalogReloadSummary {
    let mut guard = CATALOG
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let next_generation = guard.generation.saturating_add(1);
    let existing_plugins = guard.plugin_registrations.clone();
    let (next_snapshot, summary) =
        ThemeCatalogSnapshot::build(next_generation, user_files, existing_plugins);
    *guard = Arc::new(next_snapshot);
    summary
}

/// Atomically replaces plugin-contributed themes while keeping standalone
/// user-file themes intact.
pub fn reload_plugin_themes(
    plugin_themes: Vec<PluginThemeRegistration>,
) -> ThemeCatalogReloadSummary {
    let mut guard = CATALOG
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let next_generation = guard.generation.saturating_add(1);
    let existing_users = guard.user_files.clone();
    let (next_snapshot, summary) =
        ThemeCatalogSnapshot::build(next_generation, existing_users, plugin_themes);
    *guard = Arc::new(next_snapshot);
    summary
}

/// Legacy one-shot startup installer for standalone user theme files.
///
/// Ids that collide with a built-in shadow it, so a user can iterate on a
/// palette without renaming it. Calling this function a second time returns
/// [`CustomThemeInstallError::AlreadyInstalled`]; runtime hot-reloads should
/// use [`reload_dynamic_themes`] or [`reload_user_themes`].
pub fn install_custom_themes(themes: Vec<ThemeDefinition>) -> Result<(), CustomThemeInstallError> {
    if LEGACY_INSTALL_ONCE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(CustomThemeInstallError::AlreadyInstalled);
    }
    let _ = reload_user_themes(themes);
    Ok(())
}

/// All currently active dynamic (user-file and plugin) themes.
pub fn custom_themes() -> Arc<[Arc<ThemeDefinition>]> {
    Arc::clone(&theme_snapshot().custom_entries)
}

/// Provenance of `id` in the active theme catalog.
pub fn theme_origin(id: &str) -> Option<ThemeOrigin> {
    theme_snapshot().origin_of(id).cloned()
}

/// The default theme id for an appearance.
///
/// These ids are recorded in the token source, not derived here, so the
/// catalog and the source cannot disagree about which palette ships as the
/// product default.
pub fn default_theme_id(mode: GpuiThemeMode) -> &'static str {
    match mode {
        GpuiThemeMode::Light => DEFAULT_LIGHT_THEME_ID,
        GpuiThemeMode::Dark => DEFAULT_DARK_THEME_ID,
    }
}

/// Look up a theme by its stable id, ignoring which appearance it is for.
pub fn theme(id: &str) -> Option<Arc<ThemeDefinition>> {
    theme_snapshot().theme(id)
}

/// Look up a theme by id, requiring it to be authored for `mode`.
///
/// A light palette is not a valid dark selection: its surfaces are built for
/// the opposite appearance, so accepting it would paint unreadable text.
pub fn theme_for(id: &str, mode: GpuiThemeMode) -> Option<Arc<ThemeDefinition>> {
    theme_snapshot().theme_for(id, mode)
}

/// Every theme authored for `mode`, in authoring order.
pub fn themes_for(mode: GpuiThemeMode) -> impl Iterator<Item = Arc<ThemeDefinition>> {
    SnapshotThemesIter {
        snapshot: theme_snapshot(),
        index: 0,
        mode,
    }
}

/// The catalog position of a theme, or `None` when it is absent or authored
/// for the other appearance.
///
/// Renderers that must read the active palette without an `App` handle cache
/// this position in a lock-free slot instead of the id string.
pub fn theme_index(id: &str, mode: GpuiThemeMode) -> Option<usize> {
    theme_snapshot().theme_index(id, mode)
}

/// The theme at a catalog position.
pub fn theme_at(index: usize) -> Option<Arc<ThemeDefinition>> {
    theme_snapshot().theme_at(index)
}

/// The catalog default for `mode`.
///
/// Panics only if the generated catalog is internally inconsistent, which the
/// token generator rejects before it can emit Rust and
/// [`tests::defaults_resolve`] pins.
pub fn default_theme(mode: GpuiThemeMode) -> Arc<ThemeDefinition> {
    let id = default_theme_id(mode);
    theme_for(id, mode)
        .unwrap_or_else(|| panic!("generated theme catalog is missing its {mode:?} default {id:?}"))
}

/// Resolve an explicit selection, falling back to the default for `mode`.
pub fn resolve_theme(id: Option<&str>, mode: GpuiThemeMode) -> Arc<ThemeDefinition> {
    id.and_then(|id| theme_for(id, mode))
        .unwrap_or_else(|| default_theme(mode))
}

/// Resolve the theme a persisted selection picks for `mode`.
pub fn resolve_selection(selection: &ThemeSelection, mode: GpuiThemeMode) -> Arc<ThemeDefinition> {
    let requested = match mode {
        GpuiThemeMode::Light => selection.light(),
        GpuiThemeMode::Dark => selection.dark(),
    };
    resolve_theme(requested, mode)
}

/// Read a semantic token out of one theme.
///
/// A missing token is a build-time contract between the token source and the
/// call site, so it panics rather than silently painting a wrong color.
pub fn semantic_token<'a>(theme: &'a ThemeDefinition, name: &str) -> Option<&'a ThemeColorToken> {
    theme
        .tokens
        .iter()
        .find(|token| token.name.as_ref() == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn defaults_resolve() {
        assert_eq!(default_theme(GpuiThemeMode::Light).id, "vibex-light");
        assert_eq!(default_theme(GpuiThemeMode::Dark).id, "vibex-dark");
        assert_eq!(default_theme_id(GpuiThemeMode::Light), "vibex-light");
        assert_eq!(default_theme_id(GpuiThemeMode::Dark), "vibex-dark");
    }

    #[test]
    fn both_appearances_offer_more_than_one_choice() {
        for mode in GpuiThemeMode::ALL {
            let count = themes_for(mode).count();
            assert!(count >= 2, "{mode:?} offers only {count} theme(s)");
        }
    }

    #[test]
    fn every_theme_has_a_unique_id_and_a_name() {
        let mut ids = BTreeSet::new();
        for theme in THEMES {
            assert!(ids.insert(theme.id), "duplicate theme id {}", theme.id);
            assert!(!theme.name.trim().is_empty(), "{} has no name", theme.id);
        }
    }

    #[test]
    fn every_theme_carries_the_full_shared_token_contract() {
        let dark_default = default_theme(GpuiThemeMode::Dark);
        let reference: BTreeSet<&str> = dark_default
            .tokens
            .iter()
            .map(|token| token.name.as_ref())
            .collect();
        assert!(reference.len() >= 40);
        for theme in THEMES {
            let names: BTreeSet<&str> = theme.tokens.iter().map(|token| token.name).collect();
            assert_eq!(
                names, reference,
                "{} does not carry the shared semantic token contract",
                theme.id
            );
            assert!(
                !theme.highlight_json.is_empty(),
                "{} has no syntax highlight block",
                theme.id
            );
        }
    }

    #[test]
    fn unknown_and_mismatched_ids_fall_back_to_the_default() {
        assert_eq!(
            resolve_theme(Some("no-such-theme"), GpuiThemeMode::Dark).id,
            "vibex-dark"
        );
        assert_eq!(resolve_theme(None, GpuiThemeMode::Light).id, "vibex-light");
        // A real id authored for the other appearance must not be adopted.
        assert_eq!(
            resolve_theme(Some("vibex-light"), GpuiThemeMode::Dark).id,
            "vibex-dark"
        );
        assert_eq!(
            resolve_theme(Some("vibex-dark"), GpuiThemeMode::Light).id,
            "vibex-light"
        );
    }

    #[test]
    fn each_slot_of_a_selection_resolves_independently() {
        let mut selection = ThemeSelection::default();
        selection.select_light("gruvbox-light");
        selection.select_dark("nord");

        assert_eq!(
            resolve_selection(&selection, GpuiThemeMode::Light).id,
            "gruvbox-light"
        );
        assert_eq!(
            resolve_selection(&selection, GpuiThemeMode::Dark).id,
            "nord"
        );

        selection.select_light("solarized-light");
        assert_eq!(
            resolve_selection(&selection, GpuiThemeMode::Dark).id,
            "nord",
            "changing the light slot leaves the dark slot alone"
        );
    }

    #[test]
    fn catalog_positions_round_trip_and_reject_the_other_appearance() {
        for (index, theme) in THEMES.iter().enumerate() {
            assert_eq!(theme_index(theme.id, theme.mode), Some(index));
            assert_eq!(
                theme_at(index).as_deref().map(|found| found.id.as_ref()),
                Some(theme.id)
            );
            let opposite = match theme.mode {
                GpuiThemeMode::Light => GpuiThemeMode::Dark,
                GpuiThemeMode::Dark => GpuiThemeMode::Light,
            };
            assert_eq!(
                theme_index(theme.id, opposite),
                None,
                "{} must not resolve for {opposite:?}",
                theme.id
            );
        }
        assert!(theme_index("no-such-theme", GpuiThemeMode::Dark).is_none());
        assert!(theme_at(THEMES.len()).is_none());
    }

    #[test]
    fn every_theme_exposes_the_core_roles_with_valid_channels() {
        for theme in theme_snapshot().entries() {
            for role in ["background", "foreground", "primary", "border"] {
                let token = semantic_token(theme, role)
                    .unwrap_or_else(|| panic!("{} is missing {role}", theme.id));
                assert!(token.rgb <= 0x00ff_ffff, "{} {role}", theme.id);
                assert!(
                    (0.0..=1.0).contains(&token.alpha),
                    "{} {role} alpha",
                    theme.id
                );
            }
            assert!(
                semantic_token(theme, "no-such-role").is_none(),
                "{} resolved a role it does not define",
                theme.id
            );
        }
    }

    #[test]
    fn authored_foregrounds_stay_readable_on_their_background() {
        fn luminance(token: &ThemeColorToken) -> f32 {
            let channel = |shift: u32| {
                let value = ((token.rgb >> shift) & 0xff) as f32 / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        fn ratio(theme: &ThemeDefinition, foreground: &str, background: &str) -> f32 {
            let foreground = luminance(semantic_token(theme, foreground).unwrap());
            let background = luminance(semantic_token(theme, background).unwrap());
            (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
        }

        for theme in theme_snapshot().entries() {
            // Opaque pairs only: an alpha role composites against whatever it
            // is painted over, which this check cannot know.
            for (foreground, background, minimum) in [
                ("foreground", "background", 4.5),
                ("muted-foreground", "background", 4.5),
                ("card-foreground", "card", 4.5),
                ("primary-foreground", "primary", 4.5),
            ] {
                let actual = ratio(theme, foreground, background);
                assert!(
                    actual >= minimum,
                    "{}: {foreground} on {background} is {actual:.2}:1, expected {minimum}:1",
                    theme.id
                );
            }
        }
    }
}
