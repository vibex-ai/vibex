//! Procedural 3D volumetric Bot avatar rendering for the NSH Repo Hub.
//!
//! Projects any [`BotAvatar`] via [`vibex_ui::bot_avatar`] and paints it
//! synchronously on Frame 0 using native NSH `canvas` primitives (matching
//! `vibex-bot-ui`), with clean fallbacks for Emoji and CustomImage avatars.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nsh_core::{
    ResizeMode,
    canvas::{CanvasGradient, FillRule, LineCap, LineJoin},
    element::{ImageSrc, PointerEvents},
    prelude::*,
};
use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarRenderPalette, AvatarRgba,
    DEFAULT_AVATAR_DEPTH, ProjectedEye, ProjectedRibbon, SliceFillRule, compute_static_pose,
    get_or_build_volume, project_frame, resolve_bot_silhouette,
};

const STATIC_FRAME_CACHE_CAPACITY: usize = 128;
const CUSTOM_IMAGE_EXISTENCE_CACHE_CAPACITY: usize = 128;
const CUSTOM_IMAGE_EXISTENCE_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum StaticFrameSilhouetteKey {
    Silhouette {
        id: String,
        name: String,
        body_path: String,
        eye_x_bits: u32,
        eye_y_bits: u32,
        eye_spacing_bits: u32,
        eye_scale_bits: u32,
    },
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StaticFrameCacheKey {
    silhouette: StaticFrameSilhouetteKey,
    tile_color: BotAvatarColor,
    expression: BotExpressionState,
    dark: bool,
}

impl StaticFrameCacheKey {
    fn from_inputs(avatar: &BotAvatar, expression: BotExpressionState, dark: bool) -> Self {
        let silhouette = match &avatar.kind {
            BotAvatarKind::Silhouette { spec } => StaticFrameSilhouetteKey::Silhouette {
                id: spec.id.clone(),
                name: spec.name.clone(),
                body_path: spec.body_path.clone(),
                eye_x_bits: spec.eyes.x.to_bits(),
                eye_y_bits: spec.eyes.y.to_bits(),
                eye_spacing_bits: spec.eyes.spacing.to_bits(),
                eye_scale_bits: spec.eyes.scale.to_bits(),
            },
            BotAvatarKind::CustomImage { .. } | BotAvatarKind::Emoji { .. } => {
                StaticFrameSilhouetteKey::Fallback
            }
        };
        Self {
            silhouette,
            tile_color: avatar.tile_color,
            expression,
            dark,
        }
    }
}

struct StaticAvatarFrameCache {
    capacity: usize,
    tick: u64,
    entries: HashMap<StaticFrameCacheKey, (Arc<AvatarFrame>, u64)>,
}

impl StaticAvatarFrameCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, key: &StaticFrameCacheKey) -> Option<Arc<AvatarFrame>> {
        let entry = self.entries.get_mut(key)?;
        self.tick = self.tick.saturating_add(1);
        entry.1 = self.tick;
        Some(Arc::clone(&entry.0))
    }

    fn insert(&mut self, key: StaticFrameCacheKey, frame: Arc<AvatarFrame>) -> Arc<AvatarFrame> {
        if self.capacity == 0 {
            return frame;
        }
        self.tick = self.tick.saturating_add(1);
        if let Some(existing) = self.entries.get_mut(&key) {
            existing.1 = self.tick;
            return Arc::clone(&existing.0);
        }
        if self.entries.len() >= self.capacity
            && let Some(lru_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&lru_key);
        }
        self.entries.insert(key, (Arc::clone(&frame), self.tick));
        frame
    }

    fn get_or_insert_with(
        cache: &Mutex<Self>,
        key: StaticFrameCacheKey,
        build: impl FnOnce() -> AvatarFrame,
    ) -> Arc<AvatarFrame> {
        {
            let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(hit) = guard.get(&key) {
                return hit;
            }
        }
        let frame = Arc::new(build());
        let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
        guard.insert(key, frame)
    }
}

fn static_frame_cache() -> &'static Mutex<StaticAvatarFrameCache> {
    static CACHE: OnceLock<Mutex<StaticAvatarFrameCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(StaticAvatarFrameCache::new(STATIC_FRAME_CACHE_CAPACITY)))
}

struct CustomImageExistenceEntry {
    exists: bool,
    checked_at: Instant,
    last_used: u64,
}

struct CustomImageExistenceCache {
    capacity: usize,
    ttl: Duration,
    tick: u64,
    entries: HashMap<String, CustomImageExistenceEntry>,
}

impl CustomImageExistenceCache {
    fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            capacity,
            ttl,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, path: &str, now: Instant) -> Option<bool> {
        let is_fresh = self
            .entries
            .get(path)
            .is_some_and(|entry| now.saturating_duration_since(entry.checked_at) < self.ttl);
        if !is_fresh {
            return None;
        }
        self.tick = self.tick.saturating_add(1);
        if let Some(entry) = self.entries.get_mut(path) {
            entry.last_used = self.tick;
            return Some(entry.exists);
        }
        None
    }

    fn insert(&mut self, path: String, exists: bool, now: Instant) {
        if self.capacity == 0 {
            return;
        }
        self.tick = self.tick.saturating_add(1);
        if let Some(existing) = self.entries.get_mut(&path) {
            existing.exists = exists;
            existing.checked_at = now;
            existing.last_used = self.tick;
            return;
        }
        if self.entries.len() >= self.capacity {
            let ttl = self.ttl;
            self.entries
                .retain(|_, entry| now.saturating_duration_since(entry.checked_at) < ttl);
        }
        if self.entries.len() >= self.capacity
            && let Some(lru_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&lru_key);
        }
        self.entries.insert(
            path,
            CustomImageExistenceEntry {
                exists,
                checked_at: now,
                last_used: self.tick,
            },
        );
    }

    fn check_with(
        cache: &Mutex<Self>,
        trimmed_path: &str,
        now: Instant,
        probe: impl FnOnce(&Path) -> bool,
    ) -> bool {
        {
            let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(exists) = guard.get(trimmed_path, now) {
                return exists;
            }
        }
        let exists = probe(Path::new(trimmed_path));
        let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
        guard.insert(trimmed_path.to_string(), exists, now);
        exists
    }
}

fn custom_image_existence_cache() -> &'static Mutex<CustomImageExistenceCache> {
    static CACHE: OnceLock<Mutex<CustomImageExistenceCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(CustomImageExistenceCache::new(
            CUSTOM_IMAGE_EXISTENCE_CACHE_CAPACITY,
            CUSTOM_IMAGE_EXISTENCE_TTL,
        ))
    })
}

fn custom_image_file_exists(trimmed_path: &str) -> bool {
    CustomImageExistenceCache::check_with(
        custom_image_existence_cache(),
        trimmed_path,
        Instant::now(),
        Path::is_file,
    )
}

#[inline]
fn avatar_rgba_to_hsla(c: AvatarRgba) -> Hsla {
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    let packed = ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | a;
    rgba(packed).into()
}

/// Projects a canonical static 3D volumetric [`AvatarFrame`] for a Bot avatar.
pub fn project_static_avatar_frame(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    dark: bool,
) -> AvatarFrame {
    let spec = resolve_bot_silhouette(avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let state = AvatarMotionState::from(expression);
    let pose = compute_static_pose(state, AvatarMood::Neutral, None);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    project_frame(&volume, &pose, palette)
}

/// Returns a cached projected static 3D volumetric [`AvatarFrame`] for a Bot avatar,
/// avoiding per-frame 3D slice re-projection on steady render passes.
pub fn cached_static_avatar_frame(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    dark: bool,
) -> Arc<AvatarFrame> {
    let key = StaticFrameCacheKey::from_inputs(avatar, expression, dark);
    StaticAvatarFrameCache::get_or_insert_with(static_frame_cache(), key, || {
        project_static_avatar_frame(avatar, expression, dark)
    })
}

/// Translates a projected 3D [`AvatarFrame`] into direct NSH Canvas [`Painter`] commands.
pub fn paint_avatar_frame(frame: &AvatarFrame, size_px: f32) -> Painter {
    let scale = (size_px / 100.0).max(0.05);
    let mut p = Painter::new().save().scale(scale, scale);

    for ribbon in &frame.back_ribbons {
        p = paint_ribbon(p, ribbon);
    }

    for slice in &frame.slices {
        if slice.loops.is_empty() {
            continue;
        }
        p = p.begin_path();
        for poly in &slice.loops {
            if poly.len() < 3 {
                continue;
            }
            p = p.move_to(poly[0][0], poly[0][1]);
            for pt in &poly[1..] {
                p = p.line_to(pt[0], pt[1]);
            }
            p = p.close_path();
        }
        let rule = match slice.fill_rule {
            SliceFillRule::NonZero => FillRule::NonZero,
            SliceFillRule::EvenOdd => FillRule::EvenOdd,
        };
        if let Some(grad) = slice.gradient {
            let center = point(px(grad.center[0]), px(grad.center[1]));
            let radial = CanvasGradient::radial(center, px(0.0), center, px(grad.radius.max(1.0)))
                .add_color_stop(percentage(0.0), avatar_rgba_to_hsla(grad.inner_color))
                .add_color_stop(percentage(0.56), avatar_rgba_to_hsla(grad.mid_color))
                .add_color_stop(percentage(1.0), avatar_rgba_to_hsla(grad.outer_color));
            p = p.fill_style(radial).fill_with(rule);
        } else {
            p = p
                .fill_color(avatar_rgba_to_hsla(slice.fill))
                .fill_with(rule);
        }
    }

    for eye in &frame.eyes {
        match eye {
            ProjectedEye::Filled {
                polygon,
                fill,
                catchlight,
            } => {
                if polygon.len() >= 3 {
                    p = p.begin_path().move_to(polygon[0][0], polygon[0][1]);
                    for pt in &polygon[1..] {
                        p = p.line_to(pt[0], pt[1]);
                    }
                    p = p.close_path().fill_color(avatar_rgba_to_hsla(*fill)).fill();
                }
                if let Some((cp, cr, col)) = catchlight {
                    p = p
                        .begin_path()
                        .arc(cp[0], cp[1], *cr, 0.0, std::f32::consts::TAU)
                        .close_path()
                        .fill_color(avatar_rgba_to_hsla(*col))
                        .fill();
                }
            }
            ProjectedEye::Stroked {
                points,
                stroke_width,
                stroke,
            } => {
                if points.len() >= 2 {
                    p = p.begin_path().move_to(points[0][0], points[0][1]);
                    for pt in &points[1..] {
                        p = p.line_to(pt[0], pt[1]);
                    }
                    p = p
                        .stroke_color(avatar_rgba_to_hsla(*stroke))
                        .line_width(*stroke_width)
                        .line_cap(LineCap::Round)
                        .line_join(LineJoin::Round)
                        .stroke();
                }
            }
        }
    }

    for ribbon in &frame.front_ribbons {
        p = paint_ribbon(p, ribbon);
    }

    p.restore()
}

fn paint_ribbon(mut p: Painter, ribbon: &ProjectedRibbon) -> Painter {
    if ribbon.points.len() < 2 {
        return p;
    }
    let p0 = ribbon.points[0];
    let p1 = ribbon.points[ribbon.points.len() - 1];
    let grad = CanvasGradient::linear(point(px(p0[0]), px(p0[1])), point(px(p1[0]), px(p1[1])))
        .add_color_stop(
            percentage(0.0),
            avatar_rgba_to_hsla(ribbon.start_color.with_alpha(ribbon.opacity)),
        )
        .add_color_stop(
            percentage(1.0),
            avatar_rgba_to_hsla(ribbon.end_color.with_alpha(ribbon.opacity)),
        );

    p = p.begin_path().move_to(p0[0], p0[1]);
    for pt in &ribbon.points[1..] {
        p = p.line_to(pt[0], pt[1]);
    }
    p.stroke_style(grad)
        .line_width(ribbon.stroke_width)
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round)
        .stroke()
}

fn render_emoji_avatar_badge(
    emoji: &str,
    tile_color: BotAvatarColor,
    size_px: f32,
    dark: bool,
) -> View {
    let palette = AvatarRenderPalette::from_bot_color(tile_color, dark);
    let border_w = (size_px * 0.018).max(1.0);
    view()
        .size(px(size_px))
        .rounded_full()
        .bg(avatar_rgba_to_hsla(palette.badge_bg))
        .border(px(border_w))
        .border_color(avatar_rgba_to_hsla(palette.badge_border))
        .items_center()
        .justify_center()
        .child(text(emoji.trim().to_string()).text_size(px((size_px * 0.48).max(10.0))))
}

/// Renders a crisp frameless 3D volumetric Bot avatar synchronously on Frame 0
/// via native NSH `canvas`, with pointer events disabled so enclosing buttons
/// receive presses cleanly.
pub fn bot_avatar_3d(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
) -> impl IntoElement {
    let avatar_el = match &avatar.kind {
        BotAvatarKind::Emoji { emoji } if !emoji.trim().is_empty() => {
            render_emoji_avatar_badge(emoji, avatar.tile_color, size_px, dark).into_element()
        }
        BotAvatarKind::CustomImage { asset_path, .. }
            if !asset_path.trim().is_empty() && custom_image_file_exists(asset_path.trim()) =>
        {
            image(ImageSrc::from(asset_path.trim().to_string()))
                .size(px(size_px))
                .rounded_full()
                .object_fit(ResizeMode::Cover)
                .into_element()
        }
        _ => {
            let frame = cached_static_avatar_frame(avatar, expression, dark);
            canvas(move || paint_avatar_frame(&frame, size_px))
                .size(px(size_px))
                .into_element()
        }
    };

    view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .child(avatar_el)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    use nsh_core::{
        AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
        element::{IntoElement, Root, component},
        prelude::*,
    };
    use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState};
    use vibex_ui::bot_avatar::gallery_presets;

    use super::{
        CUSTOM_IMAGE_EXISTENCE_TTL, CustomImageExistenceCache, STATIC_FRAME_CACHE_CAPACITY,
        StaticAvatarFrameCache, StaticFrameCacheKey, bot_avatar_3d, cached_static_avatar_frame,
        project_static_avatar_frame, static_frame_cache,
    };

    #[derive(Default)]
    struct NoopTextEngine;

    impl TextEngine for NoopTextEngine {
        type Prepared = usize;

        fn prepare(&self, text: &AttributedText) -> usize {
            text.text.chars().count()
        }

        fn measure(&self, &chars: &usize, _: Option<Points>) -> Size<Points> {
            Size {
                width: Points(chars as f32 * 8.0),
                height: Points(16.0),
            }
        }

        fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
            TextLayout(Arc::new(()))
        }
    }

    #[test]
    fn bot_avatar_3d_projects_volumetric_slices_and_eyes() {
        let avatar = BotAvatar {
            tile_color: BotAvatarColor::Sky,
            ..BotAvatar::default()
        };
        let idle = project_static_avatar_frame(&avatar, BotExpressionState::Idle, true);
        assert!(!idle.slices.is_empty());
        assert_eq!(idle.eyes.len(), 2);

        let paused = project_static_avatar_frame(&avatar, BotExpressionState::Paused, false);
        assert!(!paused.slices.is_empty());
        assert_eq!(paused.eyes.len(), 2);
    }

    #[test]
    fn bot_avatar_3d_renders_synchronous_canvas_without_deferred_images() {
        #[component]
        fn AvatarTestRoot() -> impl IntoElement {
            let volumetric = BotAvatar {
                tile_color: BotAvatarColor::Coral,
                ..BotAvatar::default()
            };
            let emoji = BotAvatar {
                kind: BotAvatarKind::Emoji {
                    emoji: "🤖".to_string(),
                },
                tile_color: BotAvatarColor::Amber,
                ..BotAvatar::default()
            };
            view()
                .child(bot_avatar_3d(
                    &volumetric,
                    BotExpressionState::Idle,
                    22.0,
                    true,
                ))
                .child(bot_avatar_3d(
                    &emoji,
                    BotExpressionState::Paused,
                    22.0,
                    false,
                ))
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(120.0),
                height: Points(120.0),
            },
        );
        let root = Root::new::<AvatarTestRoot>(|| ());
        core.mount_root(&root);

        let mut canvas_count = 0usize;
        let mut image_count = 0usize;
        for _ in 0..4 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                if let MountItem::Create { kind, .. } = item {
                    match kind {
                        ViewKind::Canvas => canvas_count += 1,
                        ViewKind::Image => image_count += 1,
                        _ => {}
                    }
                }
            }
        }

        assert_eq!(
            canvas_count, 1,
            "volumetric 3D Bot avatar should mount a synchronous NSH canvas"
        );
        assert_eq!(
            image_count, 0,
            "volumetric and emoji Bot avatars should not depend on deferred image nodes"
        );
    }

    #[test]
    fn cached_static_avatar_frame_reuses_arc_and_separates_distinct_variants() {
        let avatar = BotAvatar {
            tile_color: BotAvatarColor::Sky,
            ..BotAvatar::default()
        };
        let first = cached_static_avatar_frame(&avatar, BotExpressionState::Idle, true);
        let second = cached_static_avatar_frame(&avatar, BotExpressionState::Idle, true);
        assert!(
            Arc::ptr_eq(&first, &second),
            "identical (avatar, expression, dark) inputs must reuse the cached Arc<AvatarFrame>"
        );

        let different_expression =
            cached_static_avatar_frame(&avatar, BotExpressionState::Working, true);
        assert!(!Arc::ptr_eq(&first, &different_expression));

        let different_theme = cached_static_avatar_frame(&avatar, BotExpressionState::Idle, false);
        assert!(!Arc::ptr_eq(&first, &different_theme));

        let different_color = cached_static_avatar_frame(
            &BotAvatar {
                tile_color: BotAvatarColor::Coral,
                ..avatar.clone()
            },
            BotExpressionState::Idle,
            true,
        );
        assert!(!Arc::ptr_eq(&first, &different_color));

        let alt_silhouette = gallery_presets()
            .into_iter()
            .nth(1)
            .expect("second gallery preset")
            .spec;
        let different_silhouette = cached_static_avatar_frame(
            &BotAvatar {
                kind: BotAvatarKind::Silhouette {
                    spec: alt_silhouette,
                },
                ..avatar
            },
            BotExpressionState::Idle,
            true,
        );
        assert!(!Arc::ptr_eq(&first, &different_silhouette));
    }

    #[test]
    fn static_frame_cache_enforces_bounded_lru_eviction() {
        let cache = Mutex::new(StaticAvatarFrameCache::new(2));
        let build_calls = AtomicUsize::new(0);

        let make_avatar = |r: u8| BotAvatar {
            tile_color: BotAvatarColor::Custom { r, g: 40, b: 80 },
            ..BotAvatar::default()
        };
        let a1 = make_avatar(1);
        let a2 = make_avatar(2);
        let a3 = make_avatar(3);

        let fetch = |avatar: &BotAvatar| {
            let key = StaticFrameCacheKey::from_inputs(avatar, BotExpressionState::Idle, true);
            StaticAvatarFrameCache::get_or_insert_with(&cache, key, || {
                build_calls.fetch_add(1, Ordering::SeqCst);
                project_static_avatar_frame(avatar, BotExpressionState::Idle, true)
            })
        };

        let f1 = fetch(&a1);
        let f2 = fetch(&a2);
        // Touch a1 so a2 becomes the least-recently-used entry.
        let f1_hit = fetch(&a1);
        assert!(Arc::ptr_eq(&f1, &f1_hit));
        assert_eq!(build_calls.load(Ordering::SeqCst), 2);

        // Inserting a3 must evict a2 while keeping a1 and remaining bounded at 2.
        let _f3 = fetch(&a3);
        assert_eq!(cache.lock().unwrap().entries.len(), 2);
        assert!(Arc::ptr_eq(&f1, &fetch(&a1)));
        assert_eq!(build_calls.load(Ordering::SeqCst), 3);

        let f2_rebuilt = fetch(&a2);
        assert!(!Arc::ptr_eq(&f2, &f2_rebuilt));
        assert_eq!(build_calls.load(Ordering::SeqCst), 4);
        assert_eq!(cache.lock().unwrap().entries.len(), 2);

        // Process-wide cache also stays bounded at STATIC_FRAME_CACHE_CAPACITY.
        for idx in 0..=(STATIC_FRAME_CACHE_CAPACITY + 8) {
            let avatar = make_avatar((idx % 255) as u8);
            let _ = cached_static_avatar_frame(&avatar, BotExpressionState::Idle, idx % 2 == 0);
        }
        assert!(
            static_frame_cache().lock().unwrap().entries.len() <= STATIC_FRAME_CACHE_CAPACITY,
            "process-wide static avatar frame cache must stay bounded"
        );
    }

    #[test]
    fn custom_image_existence_cache_avoids_repeated_stats_and_refreshes_after_ttl() {
        let cache = Mutex::new(CustomImageExistenceCache::new(
            2,
            CUSTOM_IMAGE_EXISTENCE_TTL,
        ));
        let probes = AtomicUsize::new(0);
        let disk_exists = AtomicBool::new(true);
        let t0 = Instant::now();

        let probe = |_: &std::path::Path| {
            probes.fetch_add(1, Ordering::SeqCst);
            disk_exists.load(Ordering::SeqCst)
        };

        assert!(CustomImageExistenceCache::check_with(
            &cache, "/a.png", t0, probe
        ));
        // Flip underlying state; within TTL the cached result must be reused without probing.
        disk_exists.store(false, Ordering::SeqCst);
        assert!(CustomImageExistenceCache::check_with(
            &cache,
            "/a.png",
            t0 + Duration::from_secs(2),
            probe,
        ));
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // Once TTL elapses, the cache refreshes from the filesystem probe.
        assert!(!CustomImageExistenceCache::check_with(
            &cache,
            "/a.png",
            t0 + CUSTOM_IMAGE_EXISTENCE_TTL,
            probe,
        ));
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        // Capacity cap evicts the least-recently-used entry.
        let t_later = t0 + CUSTOM_IMAGE_EXISTENCE_TTL + Duration::from_secs(1);
        let _ = CustomImageExistenceCache::check_with(&cache, "/b.png", t_later, probe);
        let _ = CustomImageExistenceCache::check_with(&cache, "/c.png", t_later, probe);
        assert_eq!(cache.lock().unwrap().entries.len(), 2);
        assert!(!cache.lock().unwrap().entries.contains_key("/a.png"));
    }
}
