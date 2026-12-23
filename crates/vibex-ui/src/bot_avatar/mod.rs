//! Procedural volumetric Bot avatar engine.
//!
//! Takes any single monochrome SVG silhouette in a `0 0 100 100` viewBox plus
//! parametric eye placement, infers a cached 3D cross-section volume, drives
//! deterministic state/mood/blink/gaze/ribbon animations, and emits either a
//! platform-neutral [`AvatarFrame`] for native canvases or standalone SVG
//! markup for compact badges and remote surfaces.

pub mod motion;
pub mod path;
pub mod render;
pub mod spec;
pub mod volume;

pub use motion::{
    AvatarAnimator, AvatarMood, AvatarMotionState, AvatarPose, BotIdlePersonality,
    CHEER_REACTION_COUNT, EyeLook, GazeTarget, OrbitRibbon, StateMarkPose, blend_poses,
    compute_blink, compute_pose, compute_pose_with_personality, compute_static_pose, hash_noise,
    hash_seed,
};
pub use path::{
    Bounds2D, Pt, edge_distance, extract_level_contours, inside_distance, is_inside_nonzero,
    loops_to_svg_path, parse_svg_path_to_polygons, polygons_bounds, signed_area,
};
pub use render::{
    AvatarFrame, AvatarRenderPalette, AvatarRgba, ProjectedEye, ProjectedRibbon, ProjectedSlice,
    SliceRadialGradient, project_frame, render_frame_svg, render_frame_svg_with_outline,
};
pub use spec::{
    AVATAR_VIEWBOX_SIZE, BASE_EYE_RADIUS, BotSilhouetteBodyJson, BotSilhouetteJson,
    LEGACY_DEFAULT_BOT_DESCRIPTION, MIN_EYE_EDGE_CLEARANCE, PresetAvatarSpec, ValidatedSilhouette,
    default_bot_description_for_avatar, gallery_preset_by_id, gallery_preset_for_avatar,
    gallery_presets, gallery_silhouette_by_id, gallery_silhouettes, is_generic_bot_description,
    parse_silhouette_json, preset_bot_bio_for_locale, to_silhouette_json, validate_silhouette,
};
pub use volume::{
    AvatarVolume, DEFAULT_AVATAR_DEPTH, EyeAnchor, EyePlane, EyeShape, PartSlice, SliceFillRule,
    VolumePart, VolumePartKind, VolumeSlice, build_volume, eye_shape_for_silhouette_id,
    get_or_build_volume,
};

use vibex_core::{
    BotAvatar, BotAvatarKind, BotExpressionState, BotSilhouetteSpec, default_bot_silhouette,
};

/// Resolves a [`BotAvatar`] to its procedural silhouette specification.
///
/// - `Silhouette` uses the validated silhouette (falling back to the default Orb if malformed).
/// - `Emoji` / `CustomImage` fall back to the default Orb if a procedural silhouette is requested.
pub fn resolve_bot_silhouette(avatar: &BotAvatar) -> BotSilhouetteSpec {
    match &avatar.kind {
        BotAvatarKind::Silhouette { spec } => {
            if validate_silhouette(spec).is_ok() {
                spec.clone()
            } else {
                default_bot_silhouette()
            }
        }
        BotAvatarKind::CustomImage { .. } | BotAvatarKind::Emoji { .. } => default_bot_silhouette(),
    }
}

/// Projects a single frame for a [`BotAvatar`] at a specific expression & time.
#[allow(clippy::too_many_arguments)]
pub fn project_bot_avatar_frame(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    time_secs: f32,
    seed: u32,
    mood: AvatarMood,
    gaze: Option<GazeTarget>,
    dark: bool,
    reduced_motion: bool,
) -> AvatarFrame {
    let spec = resolve_bot_silhouette(avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let state = AvatarMotionState::from(expression);
    let pose = compute_pose(state, time_secs, seed, mood, gaze, reduced_motion);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    project_frame(&volume, &pose, palette)
}

/// Renders a crisp static standalone SVG for a [`BotAvatar`] at the given expression state.
///
/// For `Emoji` avatars, renders a clean circular badge with the emoji glyph;
/// for `Silhouette` (and fallback) avatars, renders the volumetric 3D avatar frame.
pub fn render_bot_avatar_svg(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    dark: bool,
    size_px: u32,
) -> String {
    if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
        let size = size_px.max(16);
        let escaped = escape_xml_text(emoji);
        return format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" viewBox=\"0 0 100 100\" fill=\"none\">\
             <circle cx=\"50\" cy=\"50\" r=\"48\" fill=\"{}\" stroke=\"{}\" stroke-opacity=\"{:.2}\" stroke-width=\"1.8\"/>\
             <text x=\"50\" y=\"52\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"44\">{escaped}</text>\
             </svg>",
            palette.badge_bg.to_hex(),
            palette.badge_border.to_hex(),
            palette.badge_border.a,
        );
    }

    let spec = resolve_bot_silhouette(avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let state = AvatarMotionState::from(expression);
    let pose = compute_static_pose(state, AvatarMood::Neutral, None);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    let frame = project_frame(&volume, &pose, palette);
    render_frame_svg(&frame, size_px, false)
}

/// Renders a crisp static standalone SVG with a shape-hugging outer cutout
/// stroke (`outline_hex`) so overlapping avatars in a stacked group cluster
/// separate cleanly against any background surface.
pub fn render_bot_avatar_svg_outlined(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    dark: bool,
    size_px: u32,
    outline_hex: &str,
    outline_width: f32,
) -> String {
    if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
        let size = size_px.max(16);
        let escaped = escape_xml_text(emoji);
        let pad = (outline_width * 0.75).clamp(4.0, 18.0);
        let span = 100.0 + pad * 2.0;
        return format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" viewBox=\"{:.1} {:.1} {:.1} {:.1}\" fill=\"none\">\
             <circle cx=\"50\" cy=\"50\" r=\"48\" fill=\"{outline_hex}\" stroke=\"{outline_hex}\" stroke-width=\"{:.1}\"/>\
             <circle cx=\"50\" cy=\"50\" r=\"48\" fill=\"{}\" stroke=\"{}\" stroke-opacity=\"{:.2}\" stroke-width=\"1.8\"/>\
             <text x=\"50\" y=\"52\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"44\">{escaped}</text>\
             </svg>",
            -pad,
            -pad,
            span,
            span,
            outline_width,
            palette.badge_bg.to_hex(),
            palette.badge_border.to_hex(),
            palette.badge_border.a,
        );
    }

    let spec = resolve_bot_silhouette(avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let state = AvatarMotionState::from(expression);
    let pose = compute_static_pose(state, AvatarMood::Neutral, None);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    let frame = project_frame(&volume, &pose, palette);
    render_frame_svg_with_outline(&frame, size_px, false, Some(outline_hex), outline_width)
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{BotAvatarColor, BotSilhouetteEyes};

    #[test]
    fn all_gallery_presets_pass_strict_validation() {
        let presets = gallery_presets();
        assert_eq!(presets.len(), 15, "expected 15 curated gallery presets");
        let flagship_ids: Vec<&str> = presets.iter().take(4).map(|p| p.spec.id.as_str()).collect();
        assert_eq!(
            flagship_ids,
            vec![
                "preset-orb",
                "preset-capsule",
                "preset-kitty",
                "preset-puppy"
            ],
            "first 4 presets should be Orb, Capsule, Kitty, and Puppy"
        );
        let mut unique_ids = std::collections::HashSet::new();
        let mut unique_colors = std::collections::HashSet::new();
        let mut unique_personalities = std::collections::HashSet::new();
        for (idx, preset) in presets.iter().enumerate() {
            assert!(
                unique_ids.insert(preset.spec.id.clone()),
                "duplicate preset id {}",
                preset.spec.id
            );
            assert!(
                !preset.sample_names_en.is_empty() && !preset.sample_names_zh.is_empty(),
                "preset {} missing sample names",
                preset.spec.id
            );
            unique_colors.insert(preset.default_color);
            unique_personalities.insert(preset.personality);
            let next = &presets[(idx + 1) % presets.len()];
            assert_ne!(
                preset.default_color, next.default_color,
                "adjacent carousel presets {} and {} should not share a color",
                preset.spec.id, next.spec.id
            );
            let validated = validate_silhouette(&preset.spec).unwrap_or_else(|errs| {
                panic!(
                    "gallery preset {} failed validation: {errs:?}",
                    preset.spec.id
                );
            });
            assert!(
                validated.net_area > 500.0,
                "{} area too small",
                preset.spec.id
            );
            let vol = build_volume(&validated.spec, DEFAULT_AVATAR_DEPTH);
            assert!(
                vol.z_slices.len() >= 9,
                "{} too few z-slices",
                preset.spec.id
            );
        }
        assert_eq!(
            unique_colors.len(),
            10,
            "carousel presets should cover all 10 avatar colors"
        );
        assert_eq!(
            unique_personalities.len(),
            15,
            "every gallery preset should have its own distinct idle personality"
        );
    }

    #[test]
    fn idle_personalities_produce_distinct_poses_and_respect_reduced_motion() {
        let seed = hash_seed("preset-capsule");
        let capsule = compute_pose_with_personality(
            AvatarMotionState::Idle,
            1.25,
            seed,
            AvatarMood::Neutral,
            None,
            BotIdlePersonality::PillBounce,
            false,
        );
        let cloud = compute_pose_with_personality(
            AvatarMotionState::Idle,
            1.25,
            seed,
            AvatarMood::Neutral,
            None,
            BotIdlePersonality::SleepyFloat,
            false,
        );
        assert_ne!(capsule, cloud);
        assert!(
            cloud.eyes.slit > 0.3,
            "SleepyFloat should soften eyes into sleepy slits"
        );

        let reduced_a = compute_pose_with_personality(
            AvatarMotionState::Idle,
            0.0,
            seed,
            AvatarMood::Neutral,
            None,
            BotIdlePersonality::PuppyWag,
            true,
        );
        let reduced_b = compute_pose_with_personality(
            AvatarMotionState::Idle,
            18.5,
            seed,
            AvatarMood::Neutral,
            None,
            BotIdlePersonality::PuppyWag,
            true,
        );
        assert_eq!(reduced_a, reduced_b);
    }

    #[test]
    fn idle_choreography_chains_look_around_wide_eyes_hops_and_wink() {
        let presets = gallery_presets();
        let mut saw_look_left = false;
        let mut saw_look_right = false;
        let mut saw_wide_eyes = false;
        let mut saw_hop = false;
        let mut saw_wink = false;
        let mut saw_star = false;
        let mut saw_heart = false;
        let mut saw_laugh = false;
        let mut saw_asym = false;
        let mut saw_upper_lid = false;
        let mut saw_lower_lid = false;
        let mut saw_shy_brow = false;
        let mut saw_ring = false;

        // Sample across a 50s window across presets to ensure the chained
        // procedural choreographer exercises the full expression repertoire.
        for preset in presets.iter().take(10) {
            let seed = hash_seed(&preset.spec.id);
            for step in 0..500 {
                let t = step as f32 * 0.1;
                let pose = compute_pose_with_personality(
                    AvatarMotionState::Idle,
                    t,
                    seed,
                    AvatarMood::Neutral,
                    None,
                    preset.personality,
                    false,
                );
                if pose.gaze[0] < -0.55 {
                    saw_look_left = true;
                }
                if pose.gaze[0] > 0.55 {
                    saw_look_right = true;
                }
                if pose.eyes.perk > 0.85 {
                    saw_wide_eyes = true;
                }
                if pose.offset_y < -4.0 {
                    saw_hop = true;
                }
                if pose.eyes.wink.abs() > 0.55 {
                    saw_wink = true;
                }
                if pose.eyes.star > 0.65 {
                    saw_star = true;
                }
                if pose.eyes.heart > 0.65 {
                    saw_heart = true;
                }
                if pose.eyes.laugh > 0.65 {
                    saw_laugh = true;
                }
                if pose.eyes.asym.abs() > 0.65 {
                    saw_asym = true;
                }
                if pose.eyes.upper_lid > 0.60 {
                    saw_upper_lid = true;
                }
                if pose.eyes.lower_lid > 0.65 {
                    saw_lower_lid = true;
                }
                if pose.eyes.brow < -0.60 {
                    saw_shy_brow = true;
                }
                if pose.eyes.ring > 0.65 {
                    saw_ring = true;
                }
            }
        }

        assert!(saw_look_left, "idle choreography should look left");
        assert!(saw_look_right, "idle choreography should look right");
        assert!(saw_wide_eyes, "idle choreography should widen eyes");
        assert!(saw_hop, "idle choreography should include vertical hops");
        assert!(saw_wink, "idle choreography should include winks");
        assert!(saw_star, "idle choreography should include starry eyes");
        assert!(saw_heart, "idle choreography should include heart eyes");
        assert!(saw_laugh, "idle choreography should include > < laugh eyes");
        assert!(
            saw_asym,
            "idle choreography should include curious asym eyes"
        );
        assert!(
            saw_upper_lid,
            "idle choreography should include side-eye/drowsy upper lids"
        );
        assert!(
            saw_lower_lid,
            "idle choreography should include proud crescent lower lids"
        );
        assert!(
            saw_shy_brow,
            "idle choreography should include shy puppy brows"
        );
        assert!(
            saw_ring,
            "idle choreography should include startled ring eyes"
        );

        // Verify every expressive eye shape projects and renders valid SVG cleanly.
        let vol = get_or_build_volume(&presets[0].spec, DEFAULT_AVATAR_DEPTH);
        let palette = AvatarRenderPalette::from_bot_color(presets[0].default_color, true);
        let eye_looks = [
            EyeLook {
                perk: 1.25,
                wink: 0.9,
                ..EyeLook::default()
            },
            EyeLook {
                star: 1.0,
                ..EyeLook::default()
            },
            EyeLook {
                heart: 1.0,
                ..EyeLook::default()
            },
            EyeLook {
                laugh: 1.0,
                ..EyeLook::default()
            },
            EyeLook {
                ring: 1.0,
                ..EyeLook::default()
            },
            EyeLook {
                asym: 0.95,
                brow: 0.25,
                ..EyeLook::default()
            },
            EyeLook {
                upper_lid: 0.78,
                brow: 0.45,
                ..EyeLook::default()
            },
            EyeLook {
                lower_lid: 0.9,
                ..EyeLook::default()
            },
            EyeLook {
                brow: -0.9,
                perk: 0.6,
                ..EyeLook::default()
            },
        ];
        for eyes in eye_looks {
            let mut pose = compute_static_pose(AvatarMotionState::Idle, AvatarMood::Neutral, None);
            pose.eyes = eyes;
            let frame = project_frame(&vol, &pose, palette);
            assert_eq!(frame.eyes.len(), 2);
            let svg = render_frame_svg(&frame, 96, true);
            assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
        }
    }

    #[test]
    fn eager_and_cheering_moods_produce_distinct_expressive_poses() {
        let seed = hash_seed("preset-kitty");
        let eager = compute_pose(
            AvatarMotionState::Idle,
            0.42,
            seed,
            AvatarMood::Eager,
            None,
            false,
        );
        assert!(eager.eyes.perk > 0.9, "eager mood should brighten eyes");
        assert!(eager.offset_y < -2.0, "eager mood should perk upward");

        let mut saw_star = false;
        let mut saw_twirl = false;
        let mut saw_laugh = false;
        let mut saw_heart = false;
        let mut saw_wink = false;
        let mut saw_proud = false;
        for variant in 0..CHEER_REACTION_COUNT {
            let static_cheer =
                compute_static_pose(AvatarMotionState::Idle, AvatarMood::Cheering, None);
            assert!(
                static_cheer.ribbons.is_empty(),
                "static cheering mood should not emit orbiting ribbons"
            );

            for step in 0..19 {
                let t = step as f32 * 0.1;
                let cheering = compute_pose(
                    AvatarMotionState::Idle,
                    t,
                    variant,
                    AvatarMood::Cheering,
                    None,
                    false,
                );
                assert!(
                    cheering.ribbons.is_empty(),
                    "cheering variant {variant} should not emit orbiting ribbons"
                );
                if cheering.eyes.star > 0.7 {
                    saw_star = true;
                }
                if cheering.yaw.abs() > 2.5 {
                    saw_twirl = true;
                }
                if cheering.eyes.laugh > 0.7 {
                    saw_laugh = true;
                }
                if cheering.eyes.heart > 0.7 {
                    saw_heart = true;
                }
                if cheering.eyes.wink.abs() > 0.7 {
                    saw_wink = true;
                }
                if cheering.eyes.lower_lid > 0.7 {
                    saw_proud = true;
                }
            }
        }
        assert!(saw_star, "cheering variants should include starry hops");
        assert!(saw_twirl, "cheering variants should include 360 twirl");
        assert!(saw_laugh, "cheering variants should include > < giggle");
        assert!(saw_heart, "cheering variants should include heart float");
        assert!(saw_wink, "cheering variants should include cheeky wink");
        assert!(saw_proud, "cheering variants should include proud nod");
    }

    #[test]
    fn mug_preset_preserves_handle_cutout_hole() {
        let mug = gallery_silhouette_by_id("preset-mug").expect("mug preset exists");
        let polys = parse_svg_path_to_polygons(&mug.body_path).expect("parses cleanly");
        assert_eq!(
            polys.len(),
            3,
            "mug should have cup cylinder + handle outer + handle hole"
        );
        // Point inside the handle cutout should test outside via non-zero winding
        assert!(
            !is_inside_nonzero(&polys, 78.0, 52.0),
            "handle hole interior should be outside the silhouette"
        );
        // Point inside the mug body should test inside
        assert!(is_inside_nonzero(&polys, 43.0, 54.0));
        let vol = build_volume(&mug, DEFAULT_AVATAR_DEPTH);
        assert_eq!(vol.parts.len(), 2, "mug should decompose into cup + handle");
        assert_eq!(
            vol.parts[0].kind,
            VolumePartKind::RevolveY,
            "mug cup should automatically revolve into a 3D cylinder"
        );
        assert_eq!(
            vol.parts[1].kind,
            VolumePartKind::Inflate,
            "mug handle should inflate as a rounded handle"
        );
        assert_eq!(
            vol.parts[1].holes.len(),
            1,
            "mug handle should retain its cutout hole"
        );
    }

    #[test]
    fn custom_silhouette_json_roundtrip_and_rejection() {
        let orb = default_bot_silhouette();
        let json = to_silhouette_json(&orb);
        let parsed = parse_silhouette_json(&json).expect("roundtrip parses");
        assert_eq!(parsed.spec.id, orb.id);
        assert_eq!(parsed.spec.eyes, orb.eyes);

        // Reject eyes placed outside the silhouette
        let bad = BotSilhouetteSpec {
            id: "bad-eyes".to_string(),
            name: "Bad Eyes".to_string(),
            body_path: "M 30 30 L 70 30 L 70 70 L 30 70 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 12.0,
                spacing: 16.0,
                scale: 1.0,
            },
        };
        let errs = validate_silhouette(&bad).expect_err("eyes outside must fail");
        assert!(errs.iter().any(|e| e.contains("outside")));

        // Reject raw SVG markup tags
        let bad_markup = BotSilhouetteSpec {
            id: "bad-markup".to_string(),
            name: "Bad Markup".to_string(),
            body_path: "<svg><path d='M0 0'/></svg>".to_string(),
            eyes: BotSilhouetteEyes::default(),
        };
        assert!(validate_silhouette(&bad_markup).is_err());
    }

    #[test]
    fn poses_are_deterministic_and_reduced_motion_is_time_invariant() {
        let seed = hash_seed("bot-alpha");
        let p1 = compute_pose(
            AvatarMotionState::Working,
            1.75,
            seed,
            AvatarMood::Neutral,
            None,
            false,
        );
        let p2 = compute_pose(
            AvatarMotionState::Working,
            1.75,
            seed,
            AvatarMood::Neutral,
            None,
            false,
        );
        assert_eq!(p1, p2);

        let r1 = compute_pose(
            AvatarMotionState::Idle,
            0.0,
            seed,
            AvatarMood::Neutral,
            None,
            true,
        );
        let r2 = compute_pose(
            AvatarMotionState::Idle,
            42.5,
            seed,
            AvatarMood::Neutral,
            None,
            true,
        );
        assert_eq!(r1, r2);
    }

    #[test]
    fn all_expression_states_render_valid_svg_markup() {
        let avatar = BotAvatar {
            kind: BotAvatarKind::default(),
            tile_color: BotAvatarColor::Indigo,
            outfit: None,
            revision: 1,
        };
        for expr in [
            BotExpressionState::Idle,
            BotExpressionState::Working,
            BotExpressionState::NeedsYou,
            BotExpressionState::Waiting,
            BotExpressionState::Paused,
            BotExpressionState::Celebration,
        ] {
            let svg = render_bot_avatar_svg(&avatar, expr, true, 64);
            assert!(svg.starts_with("<svg "), "expr {expr:?} missing <svg");
            assert!(svg.ends_with("</svg>"), "expr {expr:?} missing </svg>");
            assert!(svg.contains("<path "), "expr {expr:?} has no vector paths");
            assert!(
                !svg.contains("<circle cx=\"50\" cy=\"50\" r=\"48\""),
                "expr {expr:?} should render frameless Bot silhouette without circular disc"
            );
        }
    }

    #[test]
    fn animator_blends_smoothly_across_state_transitions() {
        let mut anim = AvatarAnimator::new(hash_seed("bot-beta"), AvatarMotionState::Idle);
        let p0 = anim.advance(0.1, None, false);
        assert!((p0.body_presence - 1.0).abs() < 1e-4);

        anim.set_state(AvatarMotionState::Blocked);
        assert!(anim.is_transitioning());
        let mid = anim.advance(0.17, None, false);
        assert!(mid.body_presence > 0.0 && mid.body_presence < 1.0);

        let done = anim.advance(0.25, None, false);
        assert!(!anim.is_transitioning());
        assert!(done.body_presence < 0.01);
        assert!(matches!(done.mark, StateMarkPose::Exclamation { .. }));
    }

    fn frame_body_bounds(frame: &AvatarFrame) -> Bounds2D {
        let mut b = Bounds2D::empty();
        for slice in &frame.slices {
            b.expand_bounds(&polygons_bounds(&slice.loops));
        }
        b
    }

    #[test]
    fn orb_is_true_3d_sphere_and_capsule_is_circular_from_side() {
        let palette = AvatarRenderPalette::from_bot_color(BotAvatarColor::Coral, true);

        let orb_spec = gallery_silhouette_by_id("preset-orb").expect("orb exists");
        let orb_vol = build_volume(&orb_spec, DEFAULT_AVATAR_DEPTH);
        assert_eq!(orb_vol.parts.len(), 1);
        assert_eq!(
            orb_vol.parts[0].kind,
            VolumePartKind::RevolveY,
            "circle silhouette must automatically classify as RevolveY sphere"
        );
        for (label, yaw, pitch) in [
            ("front", 0.0_f32, 0.0_f32),
            ("side-90", std::f32::consts::FRAC_PI_2, 0.0_f32),
            ("top-80", 0.35_f32, -1.35_f32),
        ] {
            let pose = AvatarPose {
                yaw,
                pitch,
                ..AvatarPose::default()
            };
            let frame = project_frame(&orb_vol, &pose, palette);
            assert!(
                !frame.slices.is_empty(),
                "orb ({label}) should emit projected slices"
            );
            assert!(
                frame.slices.iter().all(|s| s.gradient.is_none()),
                "orb ({label}) body slices should render in crisp flat single-color union"
            );
            let b = frame_body_bounds(&frame);
            let aspect = b.width() / b.height().max(1e-4);
            assert!(
                (0.90..=1.10).contains(&aspect),
                "orb ({label}) must stay a true 3D sphere, got aspect={aspect:.3} ({}x{})",
                b.width(),
                b.height()
            );
        }

        // Capsule viewed straight from the side (yaw = 90°) collapses to a circular cross-section.
        let cap_spec = gallery_silhouette_by_id("preset-capsule").expect("capsule exists");
        let cap_vol = build_volume(&cap_spec, DEFAULT_AVATAR_DEPTH);
        assert_eq!(cap_vol.parts.len(), 1);
        assert_eq!(
            cap_vol.parts[0].kind,
            VolumePartKind::RevolveX,
            "horizontal pill silhouette must automatically classify as RevolveX"
        );
        let cap_side = project_frame(
            &cap_vol,
            &AvatarPose {
                yaw: std::f32::consts::FRAC_PI_2,
                ..AvatarPose::default()
            },
            palette,
        );
        let cb = frame_body_bounds(&cap_side);
        let cap_aspect = cb.width() / cb.height().max(1e-4);
        assert!(
            (0.85..=1.18).contains(&cap_aspect),
            "capsule side view should be circular, got aspect={cap_aspect:.3}"
        );
    }

    #[test]
    fn kitty_and_custom_ai_silhouettes_infer_multi_part_3d_volumes() {
        let palette = AvatarRenderPalette::from_bot_color(BotAvatarColor::Amber, true);

        // Kitty: pure-geometry 5-part decomposition (revolved head + revolved torso + inflated ears/tail).
        let kitty_spec = gallery_silhouette_by_id("preset-kitty").expect("kitty exists");
        let kitty_vol = build_volume(&kitty_spec, DEFAULT_AVATAR_DEPTH);
        assert_eq!(
            kitty_vol.parts.len(),
            5,
            "kitty should decompose into 5 independent parts from its SVG subpaths"
        );
        let revolved_count = kitty_vol
            .parts
            .iter()
            .filter(|p| p.kind == VolumePartKind::RevolveY)
            .count();
        let inflated_count = kitty_vol
            .parts
            .iter()
            .filter(|p| p.kind == VolumePartKind::Inflate)
            .count();
        assert_eq!(
            revolved_count, 2,
            "kitty head and sitting torso should automatically classify as RevolveY"
        );
        assert_eq!(
            inflated_count, 3,
            "kitty ears and curved tail should automatically classify as Inflate"
        );

        let kitty_top = project_frame(
            &kitty_vol,
            &AvatarPose {
                yaw: 0.65,
                pitch: -1.10,
                ..AvatarPose::default()
            },
            palette,
        );
        assert!(!kitty_top.slices.is_empty());
        assert!(
            !kitty_top.eyes.is_empty(),
            "kitty curved eyes should remain visible on the curved front rim in top-angled view"
        );

        // Cube: wide beveled box stays Inflate while centered top antenna revolves via RevolveY.
        let cube_spec = gallery_silhouette_by_id("preset-cube").expect("cube exists");
        let cube_vol = build_volume(&cube_spec, DEFAULT_AVATAR_DEPTH);
        assert_eq!(cube_vol.parts.len(), 4);
        assert_eq!(
            cube_vol.parts[0].kind,
            VolumePartKind::Inflate,
            "wide rounded cube body should stay a beveled Inflate block"
        );
        assert_eq!(
            cube_vol.parts[1].kind,
            VolumePartKind::RevolveY,
            "cube antenna should revolve around its vertical centerline"
        );

        // Brand-new AI-authored multi-part silhouette (not in any preset table):
        // symmetric mushroom cap + symmetric stem automatically revolve in 3D.
        let custom_mushroom = BotSilhouetteSpec {
            id: "ai-mushroom-custom".to_string(),
            name: "Mushroom".to_string(),
            body_path: "M 50 14 C 76 14 88 30 88 46 C 88 54 76 58 50 58 C 24 58 12 54 12 46 C 12 30 24 14 50 14 Z M 36 52 H 64 C 66 64 67 78 64 86 H 36 C 33 78 34 64 36 52 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 38.0,
                spacing: 20.0,
                scale: 1.0,
            },
        };
        let validated =
            validate_silhouette(&custom_mushroom).expect("custom AI mushroom validates");
        let mush_vol = build_volume(&validated.spec, DEFAULT_AVATAR_DEPTH);
        assert_eq!(mush_vol.parts.len(), 2);
        assert_eq!(mush_vol.parts[0].kind, VolumePartKind::RevolveY);
        assert_eq!(mush_vol.parts[1].kind, VolumePartKind::RevolveY);

        // Brand-new AI-authored organic silhouette with a CCW thumb hole (painter palette):
        // automatically inflates as a rounded 3D pebble while keeping its see-through hole open.
        let custom_palette = BotSilhouetteSpec {
            id: "ai-palette-custom".to_string(),
            name: "Palette".to_string(),
            body_path: "M 48 16 C 72 14 88 30 86 54 C 84 74 68 88 48 86 C 36 85 32 76 34 68 C 36 62 32 58 24 58 C 14 58 12 46 16 34 C 21 22 34 17 48 16 Z M 28 36 A 6 6 0 1 0 28 48 A 6 6 0 1 0 28 36 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 56.0,
                y: 48.0,
                spacing: 18.0,
                scale: 1.0,
            },
        };
        let pal_validated =
            validate_silhouette(&custom_palette).expect("custom AI palette validates");
        let pal_vol = build_volume(&pal_validated.spec, DEFAULT_AVATAR_DEPTH);
        assert_eq!(pal_vol.parts.len(), 1);
        assert_eq!(pal_vol.parts[0].kind, VolumePartKind::Inflate);
        assert_eq!(pal_vol.parts[0].holes.len(), 1);
        let pal_frame = project_frame(
            &pal_vol,
            &AvatarPose {
                yaw: 0.75,
                pitch: -0.35,
                ..AvatarPose::default()
            },
            palette,
        );
        assert!(!pal_frame.slices.is_empty());
        assert_eq!(pal_frame.eyes.len(), 2);
    }

    #[test]
    fn drag_orbit_angles_render_all_presets_cleanly() {
        let palette = AvatarRenderPalette::from_bot_color(BotAvatarColor::Amber, true);
        let specs: Vec<BotSilhouetteSpec> = gallery_presets().into_iter().map(|p| p.spec).collect();

        for spec in specs {
            let vol = build_volume(&spec, DEFAULT_AVATAR_DEPTH);
            assert!(
                !vol.parts.is_empty(),
                "built-in {} should decompose into at least one volume part",
                spec.id
            );
            for &yaw in &[0.0_f32, 0.8, 1.57, 2.4, std::f32::consts::PI] {
                for &pitch in &[-1.4_f32, -0.7, 0.0, 0.7, 1.4] {
                    let pose = AvatarPose {
                        yaw,
                        pitch,
                        ..AvatarPose::default()
                    };
                    let frame = project_frame(&vol, &pose, palette);
                    assert!(
                        !frame.slices.is_empty(),
                        "{} at yaw={yaw} pitch={pitch} produced no body slices",
                        spec.id
                    );
                    let svg = render_frame_svg(&frame, 96, false);
                    assert!(
                        svg.starts_with("<svg ") && svg.ends_with("</svg>"),
                        "{} at yaw={yaw} pitch={pitch} produced invalid SVG",
                        spec.id
                    );
                }
            }
        }
    }

    #[test]
    fn gallery_presets_vary_eye_shapes_and_render_tall_bars() {
        let presets = gallery_presets();
        let shapes: Vec<EyeShape> = presets
            .iter()
            .map(|p| eye_shape_for_silhouette_id(&p.spec.id))
            .collect();

        // Roster must mix all four resting eye shapes rather than making every Bot identical.
        for expected in [
            EyeShape::TallBar,
            EyeShape::BoldPill,
            EyeShape::RoundDot,
            EyeShape::SoftOval,
        ] {
            assert!(
                shapes.contains(&expected),
                "gallery presets should include {expected:?}"
            );
        }

        // Adjacent carousel items (including across the wrap seam) should not repeat identical eye shapes.
        for i in 0..shapes.len() {
            let next = (i + 1) % shapes.len();
            assert_ne!(
                shapes[i], shapes[next],
                "adjacent presets {} and {} should not share identical eye shapes",
                presets[i].spec.id, presets[next].spec.id
            );
        }

        let palette = AvatarRenderPalette::from_bot_color(BotAvatarColor::Emerald, true);
        let pose = AvatarPose::default();
        let eye_aspect_ratio = |preset_id: &str| -> f32 {
            let spec = gallery_silhouette_by_id(preset_id).expect("preset exists");
            let vol = build_volume(&spec, DEFAULT_AVATAR_DEPTH);
            let frame = project_frame(&vol, &pose, palette);
            let ProjectedEye::Filled { polygon, .. } = &frame.eyes[0] else {
                panic!("{preset_id} default eye should be filled");
            };
            let bounds = polygons_bounds(std::slice::from_ref(polygon));
            bounds.height() / bounds.width().max(1e-4)
        };

        assert!(
            eye_aspect_ratio("preset-capsule") > 2.4,
            "TallBar capsule eyes should render as crisp tall vertical bars"
        );
        assert!(
            eye_aspect_ratio("preset-orb") > 2.0,
            "BoldPill orb eyes should render as tall vertical bars"
        );
        assert!(
            eye_aspect_ratio("preset-kitty") > 2.0,
            "BoldPill kitty eyes should render as bold tall vertical pills"
        );
        assert!(
            eye_aspect_ratio("preset-puppy") < 1.15,
            "RoundDot puppy eyes should render as plump round dots"
        );
    }

    #[test]
    fn custom_avatar_color_renders_exact_front_face_and_contrasting_eyes() {
        let light = AvatarRenderPalette::from_bot_color(
            BotAvatarColor::Custom {
                r: 255,
                g: 232,
                b: 120,
            },
            true,
        );
        assert_eq!(light.body_front, AvatarRgba::rgb(255, 232, 120));
        assert_eq!(light.eye_ink, AvatarRgba::rgb(15, 23, 42));

        let deep = AvatarRenderPalette::from_bot_color(
            BotAvatarColor::Custom {
                r: 42,
                g: 24,
                b: 108,
            },
            true,
        );
        assert_eq!(deep.body_front, AvatarRgba::rgb(42, 24, 108));
        assert_eq!(deep.eye_ink, AvatarRgba::rgb(248, 250, 252));
    }

    #[test]
    fn monochrome_avatar_color_adapts_to_theme_and_appears_in_flagship_presets() {
        let on_dark = AvatarRenderPalette::from_bot_color(BotAvatarColor::Monochrome, true);
        assert!(
            on_dark.body_front.r >= 240
                && on_dark.body_front.g >= 240
                && on_dark.body_front.b >= 240,
            "Monochrome should render bright white on dark theme"
        );
        assert!(
            on_dark.eye_ink.r <= 32 && on_dark.eye_ink.g <= 32 && on_dark.eye_ink.b <= 32,
            "White Bot on dark theme should have dark contrasting eyes"
        );

        let on_light = AvatarRenderPalette::from_bot_color(BotAvatarColor::Monochrome, false);
        assert!(
            on_light.body_front.r <= 32
                && on_light.body_front.g <= 32
                && on_light.body_front.b <= 32,
            "Monochrome should render crisp black on light theme"
        );
        assert!(
            on_light.eye_ink.r >= 240 && on_light.eye_ink.g >= 240 && on_light.eye_ink.b >= 240,
            "Black Bot on light theme should have bright contrasting eyes"
        );

        let presets = gallery_presets();
        assert!(
            presets
                .iter()
                .take(5)
                .any(|p| p.default_color == BotAvatarColor::Monochrome),
            "Opening Create Bot carousel lineup should include a theme-adaptive black/white preset"
        );
    }

    #[test]
    fn every_gallery_preset_has_unique_localized_bios() {
        let presets = gallery_presets();
        assert_eq!(presets.len(), 15);
        let mut seen_en = std::collections::HashSet::new();
        let mut seen_zh_cn = std::collections::HashSet::new();
        let mut seen_zh_tw = std::collections::HashSet::new();

        for preset in &presets {
            assert!(!is_generic_bot_description(preset.bio_en));
            assert!(!is_generic_bot_description(preset.bio_zh_cn));
            assert!(!is_generic_bot_description(preset.bio_zh_tw));
            assert!(
                seen_en.insert(preset.bio_en),
                "duplicate bio_en on {}",
                preset.spec.id
            );
            assert!(
                seen_zh_cn.insert(preset.bio_zh_cn),
                "duplicate bio_zh_cn on {}",
                preset.spec.id
            );
            assert!(
                seen_zh_tw.insert(preset.bio_zh_tw),
                "duplicate bio_zh_tw on {}",
                preset.spec.id
            );

            let avatar = BotAvatar {
                kind: BotAvatarKind::Silhouette {
                    spec: preset.spec.clone(),
                },
                tile_color: preset.default_color,
                outfit: None,
                revision: 1,
            };
            assert_eq!(
                default_bot_description_for_avatar(&avatar, "en"),
                preset.bio_en
            );
            assert_eq!(
                default_bot_description_for_avatar(&avatar, "zh-CN"),
                preset.bio_zh_cn
            );
            assert_eq!(
                default_bot_description_for_avatar(&avatar, "zh-TW"),
                preset.bio_zh_tw
            );
        }
        assert!(is_generic_bot_description(LEGACY_DEFAULT_BOT_DESCRIPTION));
        assert!(is_generic_bot_description("   "));
    }
}
