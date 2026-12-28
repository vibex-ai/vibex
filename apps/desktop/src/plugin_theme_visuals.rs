//! Theme Pack v2 desktop visuals runtime:
//! - Theme-bundled Light/Dark wallpapers (fallback when no personal wallpaper is set)
//! - Whitelisted static SVG icon overrides (served dynamically via `VibexAssets`)
//! - Declarative non-interactive UI decorations (e.g., composer corner ornaments)
//! - Composer focus/festive border glow effects and window ambient atmosphere
//!   (`snowfall`, `stardust`, `aurora`) with `reduced_motion` support.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, BoxShadow, ElementId, Hsla, IntoElement, ObjectFit,
    ParentElement as _, Rgba, StyleRefinement, Styled as _, StyledImage as _, Window, canvas, div,
    fill, img, point, px, size,
};
use gpui_component::Icon;
use vibex_core::{
    PLUGIN_THEME_ALLOWED_ICON_SLOTS, PLUGIN_THEME_MAX_DECORATIONS, PLUGIN_THEME_MAX_SVG_BYTES,
    PluginAmbientEffect, PluginComposerBorderEffect, PluginThemeContribution,
    PluginThemeDecorationSlot, is_safe_plugin_relative_path, is_safe_plugin_svg_bytes,
};
use vibex_desktop_model::{
    BACKGROUND_IMAGE_MAX_BLUR_PERCENT, BACKGROUND_IMAGE_MAX_DIM_PERCENT, BackgroundImageFit,
    BackgroundImageUiState,
};
use vibex_ui::{GpuiThemeMode, PluginThemeRegistration};

const DYNAMIC_ASSET_PREFIX: &str = "plugin-theme-asset/";

fn short_svg_content_hash(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(bytes);
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

/// Opens a plugin theme SVG asset once without following symlinks or blocking
/// on FIFOs, verifies it is a regular file, and reads at most
/// [`PLUGIN_THEME_MAX_SVG_BYTES`] bytes before SVG sanitization runs.
fn read_bounded_plugin_svg_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let meta = fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }

    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > PLUGIN_THEME_MAX_SVG_BYTES as u64 {
        return None;
    }

    let initial_cap = (meta.len() as usize)
        .min(PLUGIN_THEME_MAX_SVG_BYTES)
        .min(64 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((PLUGIN_THEME_MAX_SVG_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > PLUGIN_THEME_MAX_SVG_BYTES {
        return None;
    }
    Some(bytes)
}

#[derive(Debug, Clone)]
pub struct ResolvedThemeWallpaper {
    pub light_path: Option<PathBuf>,
    pub dark_path: Option<PathBuf>,
    pub fit: BackgroundImageFit,
    pub dim_percent: u16,
    pub blur_percent: u16,
}

#[derive(Debug, Clone)]
pub enum DecorationMedia {
    Raster(PathBuf),
    SvgAsset(String),
}

#[derive(Debug, Clone)]
pub struct ResolvedThemeDecoration {
    pub slot: PluginThemeDecorationSlot,
    pub mode: Option<GpuiThemeMode>,
    pub media: DecorationMedia,
    pub width: f32,
    pub height: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub opacity: f32,
}

#[derive(Debug, Clone)]
pub struct ResolvedComposerBorderEffect {
    pub kind: String,
    pub colors: Vec<Hsla>,
    pub intensity: f32,
    pub animated: bool,
}

#[derive(Debug, Clone)]
pub struct ResolvedAmbientEffect {
    pub kind: String,
    pub colors: Vec<Hsla>,
    pub density: f32,
    pub speed: f32,
    pub opacity: f32,
}

#[derive(Debug, Clone, Default)]
pub struct ResolvedPluginThemeVisuals {
    pub wallpaper: Option<ResolvedThemeWallpaper>,
    pub icon_overrides: BTreeMap<String, String>,
    pub decorations: Vec<ResolvedThemeDecoration>,
    pub composer_border: Option<ResolvedComposerBorderEffect>,
    pub ambient: Option<ResolvedAmbientEffect>,
}

#[derive(Default)]
pub struct ThemeVisualsRegistry {
    by_theme_id: BTreeMap<String, ResolvedPluginThemeVisuals>,
    svg_assets: HashMap<String, Vec<u8>>,
}

fn registry() -> &'static RwLock<ThemeVisualsRegistry> {
    static REGISTRY: OnceLock<RwLock<ThemeVisualsRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(ThemeVisualsRegistry::default()))
}

/// Resolves and stages Theme Pack v2 visual assets from one enabled plugin
/// theme contribution into `batch`, strictly confining all reads to `install_dir`.
pub fn collect_visuals_for_source(
    batch: &mut ThemeVisualsRegistry,
    install_dir: &Path,
    contribution: &PluginThemeContribution,
    compiled: &[PluginThemeRegistration],
) {
    collect_visuals_for_optional_source(batch, Some(install_dir), contribution, compiled);
}

/// Resolves Theme Pack v2 visuals for live theme try-on. When `install_dir` is
/// `Some`, file-backed wallpapers, decorations, and SVG icon overrides are
/// confined to that directory; even when `install_dir` is `None`, declarative
/// `composerBorder` and `ambient` effects still apply cleanly.
pub fn collect_visuals_for_optional_source(
    batch: &mut ThemeVisualsRegistry,
    install_dir: Option<&Path>,
    contribution: &PluginThemeContribution,
    compiled: &[PluginThemeRegistration],
) {
    if compiled.is_empty() {
        return;
    }

    let canonical_root = install_dir.and_then(|dir| fs::canonicalize(dir).ok());
    let resolve_confined = |rel: &str| -> Option<PathBuf> {
        let dir = install_dir?;
        if !is_safe_plugin_relative_path(rel) {
            return None;
        }
        let candidate = dir.join(rel);
        let meta = fs::symlink_metadata(&candidate).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        if let Some(root) = &canonical_root {
            let resolved = fs::canonicalize(&candidate).ok()?;
            if !resolved.starts_with(root) {
                return None;
            }
            return Some(resolved);
        }
        Some(candidate)
    };

    // 1. Wallpaper
    let wallpaper = contribution.wallpaper.as_ref().and_then(|wp| {
        let light_path = wp.light.as_deref().and_then(&resolve_confined);
        let dark_path = wp.dark.as_deref().and_then(&resolve_confined);
        if light_path.is_none() && dark_path.is_none() {
            return None;
        }
        let fit = match wp.fit.as_deref().map(str::trim) {
            Some("contain") => BackgroundImageFit::Contain,
            _ => BackgroundImageFit::Cover,
        };
        let dim_percent = wp
            .dim_percent
            .map(u16::from)
            .unwrap_or_else(|| {
                wp.default_opacity
                    .map(|op| ((1.0 - op.clamp(0.05, 0.95)) * 100.0).round() as u16)
                    .unwrap_or(52)
            })
            .min(BACKGROUND_IMAGE_MAX_DIM_PERCENT);
        let blur_percent = wp
            .blur_percent
            .map(u16::from)
            .unwrap_or(0)
            .min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
        Some(ResolvedThemeWallpaper {
            light_path,
            dark_path,
            fit,
            dim_percent,
            blur_percent,
        })
    });

    // 2. Effects
    let composer_border = contribution
        .effects
        .as_ref()
        .and_then(|e| e.composer_border.as_ref())
        .and_then(resolve_composer_border_effect);
    let ambient = contribution
        .effects
        .as_ref()
        .and_then(|e| e.ambient.as_ref())
        .and_then(resolve_ambient_effect);

    for reg in compiled {
        let theme_id = reg.definition.id.as_ref();
        let mut icon_overrides = BTreeMap::new();
        for (slot, rel) in &contribution.icon_overrides {
            if !PLUGIN_THEME_ALLOWED_ICON_SLOTS.contains(&slot.as_str()) {
                continue;
            }
            if !rel.to_ascii_lowercase().ends_with(".svg") {
                continue;
            }
            let Some(path) = resolve_confined(rel) else {
                continue;
            };
            let Some(bytes) = read_bounded_plugin_svg_bytes(&path) else {
                continue;
            };
            if !is_safe_plugin_svg_bytes(&bytes) {
                continue;
            }
            let hash = short_svg_content_hash(&bytes);
            let asset_key = format!("{DYNAMIC_ASSET_PREFIX}{theme_id}/icon/{slot}-{hash}.svg");
            batch.svg_assets.insert(asset_key.clone(), bytes);
            icon_overrides.insert(slot.clone(), asset_key);
        }

        let mut decorations = Vec::new();
        for (idx, deco) in contribution
            .decorations
            .iter()
            .take(PLUGIN_THEME_MAX_DECORATIONS)
            .enumerate()
        {
            let Some(path) = resolve_confined(&deco.asset) else {
                continue;
            };
            let lower = deco.asset.to_ascii_lowercase();
            let media = if lower.ends_with(".svg") {
                let Some(bytes) = read_bounded_plugin_svg_bytes(&path) else {
                    continue;
                };
                if !is_safe_plugin_svg_bytes(&bytes) {
                    continue;
                }
                let hash = short_svg_content_hash(&bytes);
                let asset_key = format!("{DYNAMIC_ASSET_PREFIX}{theme_id}/deco/{idx}-{hash}.svg");
                batch.svg_assets.insert(asset_key.clone(), bytes);
                DecorationMedia::SvgAsset(asset_key)
            } else if [".png", ".webp", ".gif", ".jpg", ".jpeg"]
                .iter()
                .any(|ext| lower.ends_with(ext))
            {
                DecorationMedia::Raster(path)
            } else {
                continue;
            };

            let mode = match deco.mode.as_deref().map(str::trim) {
                Some("light") => Some(GpuiThemeMode::Light),
                Some("dark") => Some(GpuiThemeMode::Dark),
                _ => None,
            };
            let max_w = if deco.slot == PluginThemeDecorationSlot::ComposerTopEdge {
                480.0
            } else {
                200.0
            };
            decorations.push(ResolvedThemeDecoration {
                slot: deco.slot,
                mode,
                media,
                width: deco.width.clamp(12.0, max_w),
                height: deco.height.clamp(12.0, 120.0),
                offset_x: deco.offset_x.clamp(-64.0, 64.0),
                offset_y: deco.offset_y.clamp(-64.0, 64.0),
                opacity: deco.opacity.unwrap_or(1.0).clamp(0.05, 1.0),
            });
        }

        batch.by_theme_id.insert(
            theme_id.to_string(),
            ResolvedPluginThemeVisuals {
                wallpaper: wallpaper.clone(),
                icon_overrides,
                decorations,
                composer_border: composer_border.clone(),
                ambient: ambient.clone(),
            },
        );
    }
}

/// Atomically swaps the desktop's active Theme Pack v2 visuals registry.
pub fn replace_all_visuals(next: ThemeVisualsRegistry) {
    let mut guard = registry().write().unwrap_or_else(|e| e.into_inner());
    *guard = if crate::is_safe_mode() {
        ThemeVisualsRegistry::default()
    } else {
        next
    };
}

/// Serves dynamic sanitized SVG icon/decoration assets registered by enabled
/// theme plugins for `VibexAssets::load`.
pub fn load_dynamic_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    if !path.starts_with(DYNAMIC_ASSET_PREFIX) {
        return None;
    }
    let guard = registry().read().unwrap_or_else(|e| e.into_inner());
    guard.svg_assets.get(path).cloned().map(Cow::Owned)
}

fn current_theme_id(is_dark: bool) -> String {
    let mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    crate::theme::active_theme(mode).id.to_string()
}

fn with_active_visuals<R>(
    is_dark: bool,
    f: impl FnOnce(&ResolvedPluginThemeVisuals) -> R,
) -> Option<R> {
    let mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let theme = crate::theme::active_theme(mode);
    let guard = registry().read().unwrap_or_else(|e| e.into_inner());
    guard.by_theme_id.get(theme.id.as_ref()).map(f)
}

/// Returns the active plugin theme's wallpaper path and synthesized
/// `BackgroundImageUiState` when the active theme contributes one.
pub fn active_wallpaper(is_dark: bool) -> Option<(PathBuf, BackgroundImageUiState)> {
    with_active_visuals(is_dark, |vis| {
        let wp = vis.wallpaper.as_ref()?;
        let path = if is_dark {
            wp.dark_path.as_ref().or(wp.light_path.as_ref())
        } else {
            wp.light_path.as_ref().or(wp.dark_path.as_ref())
        }?
        .clone();
        if !path.is_file() {
            return None;
        }
        let state = BackgroundImageUiState {
            file: None,
            fit: wp.fit,
            dim_percent: wp.dim_percent,
            blur_percent: wp.blur_percent,
        };
        Some((path, state))
    })
    .flatten()
}

/// Resolves an overridden SVG asset path for a whitelisted UI icon slot when
/// the active plugin theme provides one.
pub fn themed_icon_path(slot: &str, is_dark: bool) -> Option<String> {
    with_active_visuals(is_dark, |vis| vis.icon_overrides.get(slot).cloned()).flatten()
}

/// Builds a GPUI [`Icon`] using the active theme's SVG override for `slot`,
/// falling back to `default_icon()` cleanly when no override is configured.
pub fn themed_icon(slot: &str, is_dark: bool, default_icon: impl FnOnce() -> Icon) -> Icon {
    match themed_icon_path(slot, is_dark) {
        Some(path) => Icon::default().path(path),
        None => default_icon(),
    }
}

/// Renders non-interactive Theme Pack v2 decorations anchored to the composer
/// (`ComposerTopLeft`, `ComposerTopRight`, `ComposerTopEdge`).
pub fn render_composer_decorations(is_dark: bool) -> Vec<AnyElement> {
    render_decorations_for_slots(
        is_dark,
        &[
            PluginThemeDecorationSlot::ComposerTopLeft,
            PluginThemeDecorationSlot::ComposerTopRight,
            PluginThemeDecorationSlot::ComposerTopEdge,
        ],
    )
}

/// Renders non-interactive Theme Pack v2 decorations anchored to the sidebar
/// footer (`SidebarFooter`).
pub fn render_sidebar_footer_decorations(is_dark: bool) -> Vec<AnyElement> {
    render_decorations_for_slots(is_dark, &[PluginThemeDecorationSlot::SidebarFooter])
}

/// Renders non-interactive Theme Pack v2 decorations anchored to the window
/// top-right corner (`WindowTopRight`).
pub fn render_window_top_right_decorations(is_dark: bool) -> Vec<AnyElement> {
    render_decorations_for_slots(is_dark, &[PluginThemeDecorationSlot::WindowTopRight])
}

fn render_decorations_for_slots(
    is_dark: bool,
    slots: &[PluginThemeDecorationSlot],
) -> Vec<AnyElement> {
    let mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    let items: Vec<ResolvedThemeDecoration> = with_active_visuals(is_dark, |vis| {
        vis.decorations
            .iter()
            .filter(|d| slots.contains(&d.slot) && d.mode.is_none_or(|m| m == mode))
            .cloned()
            .collect()
    })
    .unwrap_or_default();

    items.into_iter().map(render_single_decoration).collect()
}

fn render_single_decoration(deco: ResolvedThemeDecoration) -> AnyElement {
    let mut wrapper = div()
        .absolute()
        .w(px(deco.width))
        .h(px(deco.height))
        .opacity(deco.opacity);

    wrapper = match deco.slot {
        PluginThemeDecorationSlot::ComposerTopLeft => {
            wrapper.top(px(deco.offset_y)).left(px(deco.offset_x))
        }
        PluginThemeDecorationSlot::ComposerTopRight | PluginThemeDecorationSlot::WindowTopRight => {
            wrapper.top(px(deco.offset_y)).right(px(deco.offset_x))
        }
        PluginThemeDecorationSlot::ComposerTopEdge => wrapper
            .top(px(deco.offset_y))
            .left(px(deco.offset_x))
            .right(px(deco.offset_x))
            .w_auto(),
        PluginThemeDecorationSlot::SidebarFooter => {
            wrapper.bottom(px(deco.offset_y)).left(px(deco.offset_x))
        }
    };

    let content: AnyElement = match deco.media {
        DecorationMedia::Raster(path) => img(path)
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        DecorationMedia::SvgAsset(asset_path) => Icon::default()
            .path(asset_path)
            .w(px(deco.width))
            .h(px(deco.height))
            .into_any_element(),
    };

    wrapper.child(content).into_any_element()
}

/// Optional composer border accent color when the active plugin theme defines
/// `effects.composerBorder`.
pub fn composer_border_override(is_dark: bool, focused: bool, base_border: Hsla) -> Hsla {
    let Some(effect) = with_active_visuals(is_dark, |vis| vis.composer_border.clone()).flatten()
    else {
        return base_border;
    };
    let accent = effect.colors.first().copied().unwrap_or(base_border);
    let mix_alpha = if focused {
        (0.55 * effect.intensity).clamp(0.18, 0.85)
    } else {
        (0.32 * effect.intensity).clamp(0.12, 0.55)
    };
    Hsla {
        a: mix_alpha.max(base_border.a),
        ..accent
    }
}

/// Returns layered festive glow `BoxShadow`s for the composer surface when the
/// active plugin theme defines `effects.composerBorder`.
pub fn composer_glow_shadows(is_dark: bool, focused: bool) -> Option<Vec<BoxShadow>> {
    let effect = with_active_visuals(is_dark, |vis| vis.composer_border.clone()).flatten()?;
    let primary = effect.colors.first().copied()?;
    let secondary = effect.colors.get(1).copied().unwrap_or(primary);
    let tertiary = effect.colors.get(2).copied().unwrap_or(secondary);

    let boost = if focused { 1.0 } else { 0.58 } * effect.intensity;
    let alpha_scale = if is_dark { 1.0 } else { 0.65 };

    let shadows = match effect.kind.as_str() {
        "festive_shimmer" => vec![
            BoxShadow::new(
                px(-6.0),
                px(-2.0),
                Hsla {
                    a: (0.28 * boost * alpha_scale).clamp(0.04, 0.42),
                    ..primary
                },
            )
            .blur_radius(px(16.0)),
            BoxShadow::new(
                px(6.0),
                px(-2.0),
                Hsla {
                    a: (0.26 * boost * alpha_scale).clamp(0.04, 0.38),
                    ..secondary
                },
            )
            .blur_radius(px(18.0)),
            BoxShadow::new(
                px(0.0),
                px(5.0),
                Hsla {
                    a: (0.22 * boost * alpha_scale).clamp(0.04, 0.34),
                    ..tertiary
                },
            )
            .blur_radius(px(22.0)),
        ],
        "frost" => vec![
            BoxShadow::new(
                px(0.0),
                px(0.0),
                Hsla {
                    a: (0.30 * boost * alpha_scale).clamp(0.04, 0.45),
                    ..primary
                },
            )
            .blur_radius(px(14.0)),
            BoxShadow::new(
                px(0.0),
                px(4.0),
                Hsla {
                    a: (0.18 * boost * alpha_scale).clamp(0.04, 0.30),
                    ..secondary
                },
            )
            .blur_radius(px(20.0)),
        ],
        _ => vec![
            BoxShadow::new(
                px(0.0),
                px(0.0),
                Hsla {
                    a: (0.30 * boost * alpha_scale).clamp(0.04, 0.45),
                    ..primary
                },
            )
            .blur_radius(px(18.0)),
            BoxShadow::new(
                px(0.0),
                px(4.0),
                Hsla {
                    a: (0.20 * boost * alpha_scale).clamp(0.04, 0.32),
                    ..secondary
                },
            )
            .blur_radius(px(24.0)),
        ],
    };
    Some(shadows)
}

/// Renders a subtle animated festive border sheen overlay inside the composer
/// wrapper when `effects.composerBorder.animated == true` and `reduced_motion`
/// is disabled.
///
/// Mounted inside an isolated `motion::animated_host_cached` view on a shared
/// 20 FPS grid so ticking the shimmer never invalidates or rebuilds the parent
/// workbench view.
pub fn render_composer_border_shimmer(
    slot_key: &'static str,
    is_dark: bool,
    focused: bool,
    reduced_motion: bool,
    radius_px: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let effect = with_active_visuals(is_dark, |vis| vis.composer_border.clone()).flatten()?;
    if !effect.animated || reduced_motion {
        return None;
    }
    let c0 = effect.colors.first().copied()?;
    let c1 = effect.colors.get(1).copied().unwrap_or(c0);
    let intensity = effect.intensity * if focused { 0.85 } else { 0.48 };
    let theme_id = current_theme_id(is_dark);
    let host_key =
        ElementId::Name(format!("plugin-theme-composer-shimmer-host-{slot_key}-{theme_id}").into());
    let anim_id =
        ElementId::Name(format!("plugin-theme-composer-shimmer-{slot_key}-{theme_id}").into());

    Some(crate::motion::animated_host_cached(
        window,
        cx,
        host_key,
        StyleRefinement::default().absolute().inset_0(),
        crate::motion::AnimatedHost::new(
            StyleRefinement::default().size_full(),
            None,
            anim_id,
            crate::motion::synced_repeating_animation(Duration::from_secs(4), 20.0),
            move |delta| {
                let wave = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                let blended = Hsla {
                    h: c0.h + (c1.h - c0.h) * wave,
                    s: c0.s + (c1.s - c0.s) * wave,
                    l: c0.l + (c1.l - c0.l) * wave,
                    a: ((0.22 + 0.42 * wave) * intensity).clamp(0.08, 0.72),
                };
                div()
                    .size_full()
                    .rounded(px(radius_px))
                    .border_1()
                    .border_color(blended)
                    .into_any_element()
            },
        ),
    ))
}

/// Renders an optional animated ambient atmosphere layer (`snowfall`,
/// `stardust`, `aurora`) behind workbench content, automatically becoming
/// static when `reduced_motion == true`.
///
/// Mounted inside an isolated `motion::animated_host_cached` view on a shared
/// 20 FPS grid so ambient particle ticks splice only the atmosphere canvas
/// rather than rebuilding the entire workbench every frame.
pub fn render_ambient_effect_layer(
    is_dark: bool,
    reduced_motion: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let effect = with_active_visuals(is_dark, |vis| vis.ambient.clone()).flatten()?;
    let theme_id = current_theme_id(is_dark);

    if reduced_motion {
        return Some(paint_ambient_canvas(effect, 0.25).into_any_element());
    }

    let duration_secs = (18.0 / effect.speed.clamp(0.25, 2.0)).clamp(6.0, 45.0);
    let host_key = ElementId::Name(format!("plugin-theme-ambient-host-{theme_id}").into());
    let anim_id = ElementId::Name(format!("plugin-theme-ambient-{theme_id}").into());
    Some(crate::motion::animated_host_cached(
        window,
        cx,
        host_key,
        StyleRefinement::default().absolute().inset_0(),
        crate::motion::AnimatedHost::new(
            StyleRefinement::default().size_full().overflow_hidden(),
            None,
            anim_id,
            crate::motion::synced_repeating_animation(Duration::from_secs_f32(duration_secs), 20.0),
            move |delta| paint_ambient_canvas(effect.clone(), delta).into_any_element(),
        ),
    ))
}

fn paint_ambient_canvas(effect: ResolvedAmbientEffect, delta: f32) -> impl IntoElement {
    let count = ((effect.density * 52.0).round() as usize).clamp(12, 64);
    let colors = effect.colors;
    let kind = effect.kind;
    let base_opacity = effect.opacity;

    div().absolute().inset_0().overflow_hidden().child(
        canvas(
            move |_bounds, _window, _cx| {},
            move |bounds, _state, window, _cx| {
                let w = f32::from(bounds.size.width).max(1.0);
                let h = f32::from(bounds.size.height).max(1.0);
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);

                match kind.as_str() {
                    "aurora" => {
                        for band in 0..3usize {
                            let c = colors[band % colors.len()];
                            let phase = (delta + band as f32 * 0.33) * std::f32::consts::TAU;
                            let cx_pt = ox + w * (0.22 + 0.28 * band as f32 + 0.06 * phase.sin());
                            let cy_pt = oy + h * (0.08 + 0.04 * (phase * 0.7).cos());
                            let rx = w * 0.34;
                            let ry = (h * 0.20).clamp(90.0, 220.0);
                            let ribbon = Bounds::new(
                                point(px(cx_pt - rx * 0.5), px(cy_pt - ry * 0.5)),
                                size(px(rx), px(ry)),
                            );
                            window.paint_quad(
                                fill(
                                    ribbon,
                                    Hsla {
                                        a: (base_opacity * 0.22).clamp(0.02, 0.16),
                                        ..c
                                    },
                                )
                                .corner_radii(px(ry * 0.5)),
                            );
                        }
                    }
                    "stardust" => {
                        for i in 0..count {
                            let seed_x = hash_unit(i as u32 * 73 + 11);
                            let seed_y = hash_unit(i as u32 * 139 + 29);
                            let seed_r = hash_unit(i as u32 * 211 + 43);
                            let phase =
                                (delta * std::f32::consts::TAU) + seed_x * std::f32::consts::TAU;
                            let twinkle = 0.35
                                + 0.65
                                    * (0.5
                                        + 0.5
                                            * (phase * 2.0 + seed_y * std::f32::consts::TAU).sin());
                            let x = ox + ((seed_x + delta * (0.04 + 0.06 * seed_r)) % 1.0) * w;
                            let y = oy + ((seed_y + 0.03 * phase.sin()).rem_euclid(1.0)) * h;
                            let radius = 1.4 + seed_r * 2.6;
                            let c = colors[i % colors.len()];
                            let quad = Bounds::new(
                                point(px(x - radius), px(y - radius)),
                                size(px(radius * 2.0), px(radius * 2.0)),
                            );
                            window.paint_quad(
                                fill(
                                    quad,
                                    Hsla {
                                        a: (base_opacity * twinkle * (0.45 + 0.55 * seed_r))
                                            .clamp(0.03, 0.75),
                                        ..c
                                    },
                                )
                                .corner_radii(px(radius)),
                            );
                        }
                    }
                    _ => {
                        // Gentle layered snowfall with integer fall cycles so
                        // `delta` 0 -> 1 loops seamlessly with zero jump.
                        for i in 0..count {
                            let seed_x = hash_unit(i as u32 * 97 + 7);
                            let seed_y = hash_unit(i as u32 * 193 + 17);
                            let seed_r = hash_unit(i as u32 * 313 + 31);
                            let cycles = if seed_r > 0.65 { 2.0 } else { 1.0 };
                            let y_norm = (seed_y + delta * cycles).rem_euclid(1.0);
                            let sway = ((delta * std::f32::consts::TAU * cycles)
                                + seed_x * std::f32::consts::TAU)
                                .sin()
                                * (8.0 + seed_r * 16.0);
                            let x = ox + (seed_x * w + sway).rem_euclid(w);
                            let y = oy + y_norm * h;
                            let radius = 1.3 + seed_r * 2.9;
                            let c = colors[i % colors.len()];
                            // Soft edge fade at top & bottom of viewport.
                            let edge = (y_norm * 10.0).min(1.0) * ((1.0 - y_norm) * 10.0).min(1.0);
                            let alpha =
                                (base_opacity * edge * (0.35 + 0.65 * seed_r)).clamp(0.02, 0.72);
                            let quad = Bounds::new(
                                point(px(x - radius), px(y - radius)),
                                size(px(radius * 2.0), px(radius * 2.0)),
                            );
                            window.paint_quad(
                                fill(quad, Hsla { a: alpha, ..c }).corner_radii(px(radius)),
                            );
                        }
                    }
                }
            },
        )
        .size_full(),
    )
}

fn hash_unit(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 16_777_215.0
}

fn parse_hex_hsla(raw: &str) -> Option<Hsla> {
    let trimmed = raw.trim().strip_prefix('#')?;
    if trimmed.len() != 6 && trimmed.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
    let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
    let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
    let a = if trimmed.len() == 8 {
        u8::from_str_radix(&trimmed[6..8], 16).ok()?
    } else {
        255
    };
    Some(
        Rgba {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: f32::from(a) / 255.0,
        }
        .into(),
    )
}

fn resolve_composer_border_effect(
    raw: &PluginComposerBorderEffect,
) -> Option<ResolvedComposerBorderEffect> {
    if !matches!(raw.kind.as_str(), "glow" | "festive_shimmer" | "frost") {
        return None;
    }
    let colors: Vec<Hsla> = raw
        .colors
        .iter()
        .filter_map(|c| parse_hex_hsla(c))
        .take(3)
        .collect();
    if colors.is_empty() {
        return None;
    }
    Some(ResolvedComposerBorderEffect {
        kind: raw.kind.clone(),
        colors,
        intensity: raw.intensity.unwrap_or(0.72).clamp(0.1, 1.0),
        animated: raw.animated,
    })
}

fn resolve_ambient_effect(raw: &PluginAmbientEffect) -> Option<ResolvedAmbientEffect> {
    if !matches!(raw.kind.as_str(), "snowfall" | "stardust" | "aurora") {
        return None;
    }
    let mut colors: Vec<Hsla> = raw
        .colors
        .iter()
        .filter_map(|c| parse_hex_hsla(c))
        .take(3)
        .collect();
    if colors.is_empty() {
        colors.push(
            Rgba {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            }
            .into(),
        );
    }
    Some(ResolvedAmbientEffect {
        kind: raw.kind.clone(),
        colors,
        density: raw.density.unwrap_or(0.55).clamp(0.1, 1.0),
        speed: raw.speed.unwrap_or(0.85).clamp(0.2, 2.0),
        opacity: raw.opacity.unwrap_or(0.45).clamp(0.05, 0.8),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{PluginThemeDecoration, PluginThemeEffects, PluginThemeWallpaper};

    #[test]
    fn resolves_confined_v2_visuals_and_rejects_unsafe_svg() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("assets")).unwrap();
        fs::write(dir.path().join("assets/wp-dark.png"), b"pngdata").unwrap();
        fs::write(
            dir.path().join("assets/send.svg"),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M12 2v20\"/></svg>",
        )
        .unwrap();
        fs::write(
            dir.path().join("assets/evil.svg"),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"><script>x</script></svg>",
        )
        .unwrap();
        fs::write(dir.path().join("assets/hat.png"), b"pnghat").unwrap();

        let (compiled, errs) = vibex_ui::load_plugin_themes_str(
            "vibex-ai.christmas-theme",
            "christmas-theme",
            "0.2.0",
            r##"{"schemaVersion":"vibex-theme-file.v1","themes":[{"id":"hearth-dark","name":"Hearth Dark","mode":"dark","semanticColors":{"background":"#0c1410","foreground":"#f4efe4"}}]}"##,
        )
        .unwrap();
        assert!(errs.is_empty());

        let mut icons = BTreeMap::new();
        icons.insert("composer_send".to_owned(), "assets/send.svg".to_owned());
        icons.insert("brand_mark".to_owned(), "assets/evil.svg".to_owned());

        let contrib = PluginThemeContribution {
            path: "themes/christmas.json".to_owned(),
            wallpaper: Some(PluginThemeWallpaper {
                dark: Some("assets/wp-dark.png".to_owned()),
                dim_percent: Some(58),
                ..Default::default()
            }),
            icon_overrides: icons,
            decorations: vec![PluginThemeDecoration {
                slot: PluginThemeDecorationSlot::ComposerTopLeft,
                asset: "assets/hat.png".to_owned(),
                mode: None,
                width: 48.0,
                height: 48.0,
                offset_x: -10.0,
                offset_y: -22.0,
                opacity: Some(0.95),
            }],
            effects: Some(PluginThemeEffects {
                composer_border: Some(PluginComposerBorderEffect {
                    kind: "festive_shimmer".to_owned(),
                    colors: vec!["#c7343a".to_owned(), "#e6b85c".to_owned()],
                    intensity: Some(0.8),
                    animated: true,
                }),
                ambient: Some(PluginAmbientEffect {
                    kind: "snowfall".to_owned(),
                    colors: vec!["#ffffff".to_owned(), "#f7e5b4".to_owned()],
                    density: Some(0.6),
                    speed: Some(0.9),
                    opacity: Some(0.5),
                }),
            }),
        };

        let mut batch = ThemeVisualsRegistry::default();
        collect_visuals_for_source(&mut batch, dir.path(), &contrib, &compiled);
        let vis = batch
            .by_theme_id
            .get("christmas-theme--hearth-dark")
            .expect("visuals registered");
        assert!(vis.wallpaper.as_ref().unwrap().dark_path.is_some());
        assert_eq!(vis.wallpaper.as_ref().unwrap().dim_percent, 58);
        assert!(vis.icon_overrides.contains_key("composer_send"));
        // Unsafe SVG must be dropped.
        assert!(!vis.icon_overrides.contains_key("brand_mark"));
        assert_eq!(vis.decorations.len(), 1);
        assert!(vis.composer_border.is_some());
        assert!(vis.ambient.is_some());
    }

    #[test]
    fn bounded_plugin_svg_reader_rejects_oversized_empty_non_regular_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        fs::create_dir_all(&assets).unwrap();

        let valid_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 1h22"/></svg>"#;
        let valid_path = assets.join("ok.svg");
        fs::write(&valid_path, valid_svg).unwrap();
        assert_eq!(
            read_bounded_plugin_svg_bytes(&valid_path).as_deref(),
            Some(valid_svg.as_slice())
        );

        let empty_path = assets.join("empty.svg");
        fs::write(&empty_path, b"").unwrap();
        assert!(read_bounded_plugin_svg_bytes(&empty_path).is_none());

        let oversized_path = assets.join("oversized.svg");
        let oversized_file = fs::File::create(&oversized_path).unwrap();
        oversized_file
            .set_len((PLUGIN_THEME_MAX_SVG_BYTES as u64) + 1)
            .unwrap();
        drop(oversized_file);
        assert!(read_bounded_plugin_svg_bytes(&oversized_path).is_none());

        let subdir = assets.join("subdir.svg");
        fs::create_dir(&subdir).unwrap();
        assert!(read_bounded_plugin_svg_bytes(&subdir).is_none());

        #[cfg(unix)]
        {
            let link_path = assets.join("link.svg");
            std::os::unix::fs::symlink(&valid_path, &link_path).unwrap();
            assert!(
                read_bounded_plugin_svg_bytes(&link_path).is_none(),
                "symlink SVG must be rejected by O_NOFOLLOW"
            );
        }

        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            let fifo_path = assets.join("blocked.svg");
            let c_path = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            assert!(
                read_bounded_plugin_svg_bytes(&fifo_path).is_none(),
                "FIFO SVG must be rejected without blocking"
            );
        }

        // Verify collection drops oversized and symlinked icon/decoration SVGs.
        let (compiled, errs) = vibex_ui::load_plugin_themes_str(
            "vibex-ai.bounds-theme",
            "bounds-theme",
            "0.2.0",
            r##"{"schemaVersion":"vibex-theme-file.v1","themes":[{"id":"bounds-dark","name":"Bounds Dark","mode":"dark","semanticColors":{"background":"#111111","foreground":"#eeeeee"}}]}"##,
        )
        .unwrap();
        assert!(errs.is_empty());

        let mut icons = BTreeMap::new();
        icons.insert(
            "composer_send".to_owned(),
            "assets/oversized.svg".to_owned(),
        );
        #[cfg(unix)]
        icons.insert("brand_mark".to_owned(), "assets/link.svg".to_owned());

        let contrib = PluginThemeContribution {
            path: "themes/bounds.json".to_owned(),
            wallpaper: None,
            icon_overrides: icons,
            decorations: vec![PluginThemeDecoration {
                slot: PluginThemeDecorationSlot::ComposerTopLeft,
                asset: "assets/oversized.svg".to_owned(),
                mode: None,
                width: 32.0,
                height: 32.0,
                offset_x: 0.0,
                offset_y: 0.0,
                opacity: Some(1.0),
            }],
            effects: None,
        };

        let mut batch = ThemeVisualsRegistry::default();
        collect_visuals_for_source(&mut batch, dir.path(), &contrib, &compiled);
        let vis = batch
            .by_theme_id
            .get("bounds-theme--bounds-dark")
            .expect("theme registered");
        assert!(vis.icon_overrides.is_empty());
        assert!(vis.decorations.is_empty());
        assert!(batch.svg_assets.is_empty());
    }
}
