//! Procedural 3D volumetric Bot avatar rendering for the NSH Repo Hub.
//!
//! Projects any [`BotAvatar`] via [`vibex_ui::bot_avatar`] and paints it
//! synchronously on Frame 0 using native NSH `canvas` primitives (matching
//! `vibex-bot-ui`), with clean fallbacks for Emoji and CustomImage avatars.

use std::path::Path;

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
            if !asset_path.trim().is_empty() && Path::new(asset_path.trim()).is_file() =>
        {
            image(ImageSrc::from(asset_path.trim().to_string()))
                .size(px(size_px))
                .rounded_full()
                .object_fit(ResizeMode::Cover)
                .into_element()
        }
        _ => {
            let frame = project_static_avatar_frame(avatar, expression, dark);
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
    use std::sync::Arc;

    use nsh_core::{
        AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
        element::{IntoElement, Root, component},
        prelude::*,
    };
    use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState};

    use super::{bot_avatar_3d, project_static_avatar_frame};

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
}
