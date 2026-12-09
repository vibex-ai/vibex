//! Interactive horizontal looping 3D preset avatar carousel & full-bleed
//! adoption stage.
//!
//! Provides two surfaces powered by the same procedural 3D avatar engine:
//! 1. [`bot_adoption_stage`] — Full-bleed Grok Bot–inspired hero parade stage
//!    for the Bot Adoption Studio:
//!    - 15 curated Bot silhouettes glide smoothly right-to-left with distinct
//!      per-Bot idle personalities (`BotIdlePersonality`) and staggered depth.
//!    - Hovering pauses scroll, wakes the hovered Bot (`AvatarMood::Eager`),
//!      and turns neighbors toward the pointer.
//!    - Global cursor gaze tracking keeps Bots looking toward the pointer even
//!      while the user names or configures their Bot below the stage.
//!    - Clicking a Bot springs it smoothly to the exact horizontal center at
//!      hero scale (`1.38x`) while softly dimming wing companions (`0.80x`,
//!      `0.34x` alpha); clicking the centered hero pets it (`AvatarMood::Cheering`).
//!    - Typing in the name field triggers a warm nod; hovering the Adopt CTA
//!      makes the centered Bot eagerly glance downward toward the button.
//! 2. [`avatar_preset_carousel`] — Compact inline carousel strip kept for the
//!    Bot Inspector quick-edit drawer.

use std::sync::Arc;

use nsh_core::{
    canvas::CanvasGradient,
    element::{ResponderEvent, TouchClaim},
    prelude::*,
};
use vibex_core::{BotAvatarColor, BotSilhouetteSpec};
use vibex_ui::bot_avatar::{
    AvatarMood, AvatarMotionState, AvatarRenderPalette, AvatarVolume, CHEER_REACTION_COUNT,
    DEFAULT_AVATAR_DEPTH, GazeTarget, PresetAvatarSpec, compute_pose_with_personality,
    gallery_presets, get_or_build_volume, hash_seed, project_frame,
};

use crate::{
    avatar::{AvatarLiveClock, AvatarOrbitDrag, claim_avatar_orbit_drag, paint_avatar_frame_into},
    bridge::BotSpaceLocale,
    controls::icon_btn,
    icons,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

/// Logical height of the adoption parade canvas (excluding caption).
pub const ADOPTION_STAGE_HEIGHT: f32 = 236.0;
/// Maximum horizontal width of the centered adoption showcase stage.
pub const ADOPTION_STAGE_MAX_WIDTH: f32 = 820.0;
const ADOPTION_SLOT_STEP: f32 = 148.0;
const ADOPTION_BASE_AVATAR_SIZE: f32 = 102.0;
const ADOPTION_SCROLL_SPEED: f32 = 40.0;

fn pick_next_cheer_seed(prev_seed: u32, salt: u32, now_secs: f32) -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let mut mixed = prev_seed.wrapping_mul(0x9E37_79B9)
        ^ salt.wrapping_mul(0x85EB_CA6B)
        ^ now_secs.to_bits()
        ^ nanos;
    mixed ^= mixed >> 16;
    mixed = mixed.wrapping_mul(0x7FEB_352D);
    mixed ^= mixed >> 15;
    let prev_var = prev_seed % CHEER_REACTION_COUNT;
    let mut next_var = mixed % CHEER_REACTION_COUNT;
    if next_var == prev_var {
        next_var =
            (next_var + 1 + ((mixed >> 4) % (CHEER_REACTION_COUNT - 1))) % CHEER_REACTION_COUNT;
    }
    let dir_bit = (mixed >> 3) & 1;
    dir_bit * CHEER_REACTION_COUNT + next_var
}

#[derive(Debug, Clone)]
struct CarouselRuntime {
    scroll_offset: f32,
    scroll_vel: f32,
    target_scroll: Option<f32>,
    initialized: bool,
    viewport_width: f32,
    root_width: f32,
    hovered: bool,
    cursor_pos: Option<(f32, f32)>,
    global_cursor: Option<(f32, f32)>,
    last_ptr_seen: Option<(f32, f32)>,
    last_ptr_move_time: f32,
    celebrate_id: Option<String>,
    celebrate_start: f32,
    celebrate_until: f32,
    celebrate_seed: u32,
    nod_until: f32,
    cta_hovered: bool,
    last_time: f32,
    slot_scales: Vec<f32>,
    slot_alphas: Vec<f32>,
    /// Active selection tracked inside runtime so layout resizes keep the hero centered.
    centered_index: Option<usize>,
    /// Slot currently being orbited via mouse press-and-drag (or springing back).
    orbit_slot: Option<usize>,
    orbit: AvatarOrbitDrag,
}

impl Default for CarouselRuntime {
    fn default() -> Self {
        Self {
            scroll_offset: 0.0,
            scroll_vel: 0.0,
            target_scroll: None,
            initialized: false,
            viewport_width: ADOPTION_STAGE_MAX_WIDTH,
            root_width: ADOPTION_STAGE_MAX_WIDTH,
            hovered: false,
            cursor_pos: None,
            global_cursor: None,
            last_ptr_seen: None,
            last_ptr_move_time: -10.0,
            celebrate_id: None,
            celebrate_start: 0.0,
            celebrate_until: 0.0,
            celebrate_seed: 0,
            nod_until: 0.0,
            cta_hovered: false,
            last_time: -1.0,
            slot_scales: vec![1.0; 15],
            slot_alphas: vec![1.0; 15],
            centered_index: None,
            orbit_slot: None,
            orbit: AvatarOrbitDrag::default(),
        }
    }
}

/// Persistent reactive/runtime handle for an interactive preset avatar carousel
/// or adoption stage.
///
/// `Copy` so it can be stored directly inside `BotCreateSignals` and
/// `BotInspectorSignals` without reallocating across snapshot pushes.
#[derive(Clone, Copy)]
pub struct AvatarCarouselSignals {
    runtime: Stored<CarouselRuntime>,
    bump: Signal<u64>,
    hovered_index: Signal<Option<usize>>,
}

impl AvatarCarouselSignals {
    pub fn new() -> Self {
        Self {
            runtime: stored(CarouselRuntime::default()),
            bump: signal(0u64),
            hovered_index: signal(None),
        }
    }

    pub fn reset(&self) {
        self.runtime.with(|rt| {
            rt.scroll_vel = 0.0;
            rt.target_scroll = None;
            rt.initialized = false;
            rt.hovered = false;
            rt.cursor_pos = None;
            rt.global_cursor = None;
            rt.celebrate_id = None;
            rt.celebrate_start = 0.0;
            rt.celebrate_until = 0.0;
            rt.nod_until = 0.0;
            rt.cta_hovered = false;
            rt.centered_index = None;
            rt.orbit_slot = None;
            rt.orbit = AvatarOrbitDrag::default();
            rt.slot_scales.fill(1.0);
            rt.slot_alphas.fill(1.0);
        });
        self.hovered_index.set(None);
        self.trigger_repaint();
    }

    /// Releases selection lock so the adoption stage returns smoothly to free parade mode.
    pub fn release_selection(&self) {
        self.runtime.with(|rt| {
            rt.centered_index = None;
            rt.target_scroll = None;
            rt.scroll_vel = 0.0;
            rt.cta_hovered = false;
        });
        self.trigger_repaint();
    }

    /// Springs (or snaps when `!smooth`) the given preset index to exact horizontal center.
    pub fn center_preset(&self, idx: usize, preset_count: usize, smooth: bool) {
        if preset_count == 0 {
            return;
        }
        let clamped_idx = idx % preset_count;
        self.runtime.with(|rt| {
            let total_w = preset_count as f32 * ADOPTION_SLOT_STEP;
            let raw_target = centered_scroll_for_index(
                clamped_idx,
                rt.viewport_width,
                ADOPTION_SLOT_STEP,
                total_w,
            );
            rt.centered_index = Some(clamped_idx);
            rt.initialized = true;
            if smooth {
                let delta = shortest_wrapped_delta(rt.scroll_offset, raw_target, total_w);
                rt.target_scroll = Some(rt.scroll_offset + delta);
            } else {
                rt.scroll_offset = raw_target;
                rt.scroll_vel = 0.0;
                rt.target_scroll = Some(raw_target);
            }
        });
        self.trigger_repaint();
    }

    /// Updates cursor coordinates relative to the top-left of the studio canvas
    /// (X in studio root space, Y offset to stage top) so Bots track the pointer
    /// accurately even when the stage is horizontally centered.
    pub fn set_global_cursor(&self, pos: Option<(f32, f32)>) {
        self.runtime.with(|rt| {
            rt.global_cursor = pos;
        });
    }

    /// Records the enclosing studio container width so global cursor X maps
    /// cleanly onto the centered adoption stage.
    pub fn set_root_width(&self, width: f32) {
        self.runtime.with(|rt| {
            rt.root_width = width.max(rt.viewport_width);
        });
    }

    /// Triggers a brief happy nod on the centered hero Bot (e.g. while naming).
    pub fn trigger_nod(&self, now_secs: f32) {
        self.runtime.with(|rt| {
            rt.nod_until = now_secs + 0.55;
        });
    }

    /// Triggers a randomized, non-repeating celebratory reaction on a preset ID (on pick or pet).
    pub fn trigger_celebrate(&self, preset_id: &str, now_secs: f32, duration_secs: f32) {
        let salt = hash_seed(preset_id);
        self.runtime.with(|rt| {
            rt.celebrate_id = Some(preset_id.to_string());
            rt.celebrate_start = now_secs;
            rt.celebrate_until = now_secs + duration_secs;
            rt.celebrate_seed = pick_next_cheer_seed(rt.celebrate_seed, salt, now_secs);
        });
        self.trigger_repaint();
    }

    /// Updates whether the user is hovering the Adopt primary CTA button below the stage.
    pub fn set_cta_hovered(&self, hovered: bool) {
        let changed = self.runtime.with(|rt| {
            if rt.cta_hovered != hovered {
                rt.cta_hovered = hovered;
                true
            } else {
                false
            }
        });
        if changed {
            self.trigger_repaint();
        }
    }

    /// Current hovered preset index (reactive signal).
    pub fn hovered_index(&self) -> Option<usize> {
        self.hovered_index.get()
    }

    fn trigger_repaint(&self) {
        let next = self.bump.with_untracked(|v| v.wrapping_add(1));
        self.bump.set(next);
    }
}

impl Default for AvatarCarouselSignals {
    fn default() -> Self {
        Self::new()
    }
}

pub fn preset_label(preset: &PresetAvatarSpec, locale: BotSpaceLocale) -> &'static str {
    locale.tr(preset.label_en, preset.label_zh_cn, preset.label_zh_tw)
}

pub fn preset_trait(preset: &PresetAvatarSpec, locale: BotSpaceLocale) -> &'static str {
    locale.tr(preset.trait_en, preset.trait_zh_cn, preset.trait_zh_tw)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hit_test_slot(
    mx: f32,
    scroll_offset: f32,
    slot_step: f32,
    preset_count: usize,
) -> Option<usize> {
    if preset_count == 0 || slot_step <= 1.0 {
        return None;
    }
    let total_width = preset_count as f32 * slot_step;
    let world_x = (mx + scroll_offset).rem_euclid(total_width);
    let idx = (world_x / slot_step).floor() as usize;
    Some(idx % preset_count)
}

/// Computes the canonical `scroll_offset` in `[0, total_width)` that places
/// slot `idx` at exact horizontal center (`viewport_width * 0.5`).
#[inline]
fn centered_scroll_for_index(
    idx: usize,
    viewport_width: f32,
    slot_step: f32,
    total_width: f32,
) -> f32 {
    ((idx as f32 + 0.5) * slot_step - viewport_width * 0.5).rem_euclid(total_width)
}

/// Computes the signed shortest angular/modular delta from `current` to `target`
/// modulo `period`, returning a value in `[-period / 2, period / 2]`.
#[inline]
fn shortest_wrapped_delta(current: f32, target: f32, period: f32) -> f32 {
    if period <= 0.0 {
        return 0.0;
    }
    let cur_mod = current.rem_euclid(period);
    let tgt_mod = target.rem_euclid(period);
    let mut delta = tgt_mod - cur_mod;
    if delta > period * 0.5 {
        delta -= period;
    } else if delta < -period * 0.5 {
        delta += period;
    }
    delta
}

/// Maps a wheel event's point deltas `(dx, dy)` along the stronger axis to a
/// carousel `scroll_offset` delta.
#[inline]
fn carousel_wheel_step(dx: f32, dy: f32) -> f32 {
    if dx.abs() > dy.abs() { dx } else { dy }
}

/// Computes smooth alpha fade (`0.0..=1.0`) near the left and right edges of
/// the adoption stage so Bots dissolve gently into the canvas.
#[inline]
fn edge_dissolve_alpha(cx: f32, viewport_width: f32) -> f32 {
    let fade_w = (viewport_width * 0.16).clamp(56.0, 144.0);
    let left_a = smoothstep(-10.0, fade_w, cx);
    let right_a = smoothstep(-10.0, fade_w, viewport_width - cx);
    (left_a * right_a).clamp(0.0, 1.0)
}

/// Renders the centered Grok Bot–inspired hero parade & centering stage for
/// the Bot Adoption Studio.
#[allow(clippy::too_many_arguments)]
pub fn bot_adoption_stage(
    selected_idx: Option<usize>,
    selected_color: BotAvatarColor,
    custom_silhouette_override: Option<BotSilhouetteSpec>,
    preview_motion: AvatarMotionState,
    pet_whisper: Option<String>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    clock: AvatarLiveClock,
    carousel: AvatarCarouselSignals,
    on_select: impl Fn(usize, PresetAvatarSpec) + 'static,
    on_pet: impl Fn(usize, PresetAvatarSpec) + 'static,
    on_release: impl Fn() + 'static,
) -> impl IntoElement {
    let presets: Arc<Vec<PresetAvatarSpec>> = Arc::new(gallery_presets());
    let preset_count = presets.len();
    let total_width = (preset_count as f32 * ADOPTION_SLOT_STEP).max(ADOPTION_SLOT_STEP);

    // Warm/resolve cached 3D volumes & seeds once per render.
    let prepared: Arc<Vec<(PresetAvatarSpec, Arc<AvatarVolume>, u32)>> = Arc::new(
        presets
            .iter()
            .cloned()
            .map(|preset| {
                let vol = get_or_build_volume(&preset.spec, DEFAULT_AVATAR_DEPTH);
                let seed = hash_seed(&preset.spec.id);
                (preset, vol, seed)
            })
            .collect(),
    );

    // Optional custom silhouette volume (e.g. when user imports custom JSON).
    let custom_vol: Option<Arc<AvatarVolume>> = custom_silhouette_override.as_ref().and_then(|s| {
        let is_builtin = presets.iter().any(|p| p.spec.id == s.id);
        if is_builtin {
            None
        } else {
            Some(get_or_build_volume(s, DEFAULT_AVATAR_DEPTH))
        }
    });

    // Keep runtime's centered_index in sync if parent changed selection externally.
    carousel.runtime.with(|rt| {
        if rt.centered_index != selected_idx {
            rt.centered_index = selected_idx;
            if let Some(sel) = selected_idx {
                let raw_target = centered_scroll_for_index(
                    sel % preset_count,
                    rt.viewport_width,
                    ADOPTION_SLOT_STEP,
                    total_width,
                );
                let delta = shortest_wrapped_delta(rt.scroll_offset, raw_target, total_width);
                rt.target_scroll = Some(rt.scroll_offset + delta);
                rt.initialized = true;
            } else {
                rt.target_scroll = None;
            }
        }
    });

    let shadow_color: Hsla = if theme.dark {
        rgba(0x00000066).into()
    } else {
        rgba(0x0F172A1E).into()
    };

    let on_select: Arc<dyn Fn(usize, PresetAvatarSpec) + 'static> = Arc::new(on_select);
    let on_pet = Arc::new(on_pet);
    let on_release = Arc::new(on_release);

    // Step helpers for left/right edge chevrons.
    let presets_prev = Arc::clone(&presets);
    let on_select_prev = Arc::clone(&on_select);
    let presets_next = Arc::clone(&presets);
    let on_select_next = Arc::clone(&on_select);

    let step_by = move |delta: isize,
                        presets_arc: &Arc<Vec<PresetAvatarSpec>>,
                        cb: &Arc<dyn Fn(usize, PresetAvatarSpec) + 'static>| {
        if preset_count == 0 {
            return;
        }
        let now = clock.peek_time_secs();
        if let Some(cur) = selected_idx {
            let next_idx = ((cur as isize + delta).rem_euclid(preset_count as isize)) as usize;
            if let Some(preset) = presets_arc.get(next_idx).cloned() {
                carousel.center_preset(next_idx, preset_count, true);
                carousel.trigger_celebrate(&preset.spec.id, now, 1.45);
                cb(next_idx, preset);
            }
        } else {
            // In browsing mode, nudge the parade smoothly by 1.5 slots.
            carousel.runtime.with(|rt| {
                let target = rt.scroll_offset + (delta as f32) * ADOPTION_SLOT_STEP * 1.35;
                rt.target_scroll = Some(target);
            });
            carousel.trigger_repaint();
        }
    };

    let presets_press = Arc::clone(&presets);
    let on_select_press = Arc::clone(&on_select);
    let on_pet_press = Arc::clone(&on_pet);
    let prepared_paint = Arc::clone(&prepared);
    let custom_vol_paint = custom_vol;

    let stage_canvas_wrap = view()
        .relative()
        .w_full()
        .h(px(ADOPTION_STAGE_HEIGHT))
        .overflow_hidden()
        .cursor(Cursor::Grab)
        .claim_touches(TouchClaim::on_move().ask(claim_avatar_orbit_drag))
        .keep_touches(true)
        .on_responder_grant(move |ev: &ResponderEvent| {
            let now = clock.peek_time_secs();
            let mx = ev.location.x.0;
            carousel.runtime.with(|rt| {
                rt.hovered = true;
                let near_center = (mx - rt.viewport_width * 0.5).abs() < ADOPTION_SLOT_STEP * 0.72;
                let slot = if let Some(sel) = selected_idx
                    && near_center
                {
                    Some(sel)
                } else {
                    hit_test_slot(mx, rt.scroll_offset, ADOPTION_SLOT_STEP, preset_count)
                };
                if let Some(idx) = slot {
                    if rt.orbit_slot != Some(idx) {
                        rt.orbit = AvatarOrbitDrag::default();
                    }
                    rt.orbit_slot = Some(idx);
                    rt.orbit
                        .begin_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0, now);
                }
            });
            carousel.trigger_repaint();
        })
        .on_responder_move(move |ev: &ResponderEvent| {
            carousel.runtime.with(|rt| {
                rt.orbit
                    .update_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0);
            });
            carousel.trigger_repaint();
        })
        .on_responder_release(move |ev: &ResponderEvent| {
            let now = clock.peek_time_secs();
            carousel.runtime.with(|rt| {
                rt.orbit.end_drag(ev.gesture.vx, ev.gesture.vy, now);
            });
            carousel.trigger_repaint();
        })
        .on_responder_terminate(move |ev: &ResponderEvent| {
            let now = clock.peek_time_secs();
            carousel.runtime.with(|rt| {
                rt.orbit.end_drag(ev.gesture.vx, ev.gesture.vy, now);
            });
            carousel.trigger_repaint();
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0.max(240.0);
            let changed = carousel.runtime.with(|rt| {
                let width_changed = (rt.viewport_width - w).abs() > 0.5;
                rt.viewport_width = w;
                if !rt.initialized {
                    // Frame the 4 flagship Bots (Orb, Capsule, Kitty, Puppy) right in view on entry.
                    let flagship_mid_world = 2.0 * ADOPTION_SLOT_STEP;
                    rt.scroll_offset = (flagship_mid_world - w * 0.5).rem_euclid(total_width);
                    rt.initialized = true;
                    return true;
                }
                if width_changed && let Some(sel) = rt.centered_index {
                    let raw_target = centered_scroll_for_index(
                        sel % preset_count,
                        w,
                        ADOPTION_SLOT_STEP,
                        total_width,
                    );
                    rt.scroll_offset = raw_target;
                    rt.target_scroll = Some(raw_target);
                    rt.scroll_vel = 0.0;
                }
                width_changed
            });
            if changed {
                carousel.trigger_repaint();
            }
        })
        .on_mouse_enter(move |ev: &MouseEvent| {
            let mx = ev.position.x.0;
            let my = ev.position.y.0;
            let hit = carousel.runtime.with(|rt| {
                rt.hovered = true;
                rt.cursor_pos = Some((mx, my));
                hit_test_slot(mx, rt.scroll_offset, ADOPTION_SLOT_STEP, preset_count)
            });
            if carousel.hovered_index.with_untracked(|v| *v) != hit {
                carousel.hovered_index.set(hit);
            }
            carousel.trigger_repaint();
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let mx = ev.position.x.0;
            let my = ev.position.y.0;
            let hit = carousel.runtime.with(|rt| {
                rt.hovered = true;
                rt.cursor_pos = Some((mx, my));
                hit_test_slot(mx, rt.scroll_offset, ADOPTION_SLOT_STEP, preset_count)
            });
            if carousel.hovered_index.with_untracked(|v| *v) != hit {
                carousel.hovered_index.set(hit);
            }
            carousel.trigger_repaint();
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            carousel.runtime.with(|rt| {
                rt.hovered = false;
                rt.cursor_pos = None;
            });
            if carousel.hovered_index.with_untracked(|v| v.is_some()) {
                carousel.hovered_index.set(None);
            }
            carousel.trigger_repaint();
        })
        .on_wheel(move |ev: &WheelEvent| {
            let pts = ev.delta.points(px(36.0));
            let step = carousel_wheel_step(pts.x.0, pts.y.0);
            let mx = ev.position.x.0;
            let my = ev.position.y.0;
            let (hit, released) = carousel.runtime.with(|rt| {
                rt.hovered = true;
                rt.cursor_pos = Some((mx, my));
                let mut did_release = false;
                if step.abs() > 0.5 {
                    if rt.centered_index.is_some() {
                        rt.centered_index = None;
                        did_release = true;
                    }
                    rt.target_scroll = None;
                    rt.scroll_vel = 0.0;
                    rt.scroll_offset = (rt.scroll_offset + step).rem_euclid(total_width);
                }
                (
                    hit_test_slot(mx, rt.scroll_offset, ADOPTION_SLOT_STEP, preset_count),
                    did_release,
                )
            });
            if released {
                on_release();
            }
            if carousel.hovered_index.with_untracked(|v| *v) != hit {
                carousel.hovered_index.set(hit);
            }
            carousel.trigger_repaint();
        })
        .on_press(move |ev: &PressEvent| {
            let mx = ev.position.x.0;
            let now = clock.peek_time_secs();
            let hit_idx = carousel.runtime.with(|rt| {
                if rt.orbit.recently_dragged(now) {
                    return None;
                }
                hit_test_slot(mx, rt.scroll_offset, ADOPTION_SLOT_STEP, preset_count)
            });
            if let Some(idx) = hit_idx
                && let Some(preset) = presets_press.get(idx).cloned()
            {
                if selected_idx == Some(idx) {
                    // Petting the already-centered hero Bot!
                    carousel.trigger_celebrate(&preset.spec.id, now, 1.75);
                    clock.trigger_cheering();
                    on_pet_press(idx, preset);
                } else {
                    carousel.center_preset(idx, preset_count, true);
                    carousel.trigger_celebrate(&preset.spec.id, now, 1.9);
                    carousel.hovered_index.set(Some(idx));
                    clock.trigger_cheering();
                    on_select_press(idx, preset);
                }
            }
        })
        .child(
            canvas(move || {
                let reduced = reduce_motion();
                let now = clock.time_secs();
                let _ = carousel.bump.get();

                let (
                    scroll_offset,
                    viewport_width,
                    pointer_pos,
                    ptr_fresh,
                    hovered_idx,
                    celebrate_id,
                    celebrate_active,
                    celebrate_start,
                    celebrate_seed,
                    nod_active,
                    cta_hovered,
                    slot_scales,
                    slot_alphas,
                    orbit_slot,
                    orbit,
                ) = carousel.runtime.with(|rt| {
                    let dt = if rt.last_time < 0.0 {
                        0.0
                    } else {
                        (now - rt.last_time).clamp(0.0, 0.08)
                    };
                    rt.last_time = now;

                    rt.orbit.step(now, reduced);
                    if !rt.orbit.is_active() {
                        rt.orbit_slot = None;
                    }

                    // Scroll physics: spring toward target_scroll when centering/stepping,
                    // or glide smoothly right-to-left when browsing unhovered.
                    if let Some(target) = rt.target_scroll {
                        if reduced || dt <= 0.0 {
                            rt.scroll_offset = target.rem_euclid(total_width);
                            rt.scroll_vel = 0.0;
                            if rt.centered_index.is_none() {
                                rt.target_scroll = None;
                            } else {
                                rt.target_scroll = Some(rt.scroll_offset);
                            }
                        } else {
                            let err = target - rt.scroll_offset;
                            if err.abs() < 0.35 && rt.scroll_vel.abs() < 1.5 {
                                rt.scroll_offset = target.rem_euclid(total_width);
                                rt.scroll_vel = 0.0;
                                if rt.centered_index.is_none() {
                                    rt.target_scroll = None;
                                } else {
                                    rt.target_scroll = Some(rt.scroll_offset);
                                }
                            } else {
                                // Critically-damped-feel spring (stiffness 135, damping 20)
                                let accel = err * 135.0 - rt.scroll_vel * 20.0;
                                rt.scroll_vel += accel * dt;
                                rt.scroll_offset += rt.scroll_vel * dt;
                            }
                        }
                    } else if rt.centered_index.is_none()
                        && !rt.hovered
                        && !rt.orbit.dragging
                        && !reduced
                        && dt > 0.0
                    {
                        rt.scroll_offset =
                            (rt.scroll_offset + dt * ADOPTION_SCROLL_SPEED).rem_euclid(total_width);
                    }

                    let hit = rt.cursor_pos.and_then(|(mx, _)| {
                        hit_test_slot(mx, rt.scroll_offset, ADOPTION_SLOT_STEP, preset_count)
                    });

                    if rt.slot_scales.len() != preset_count {
                        rt.slot_scales.resize(preset_count, 1.0);
                    }
                    if rt.slot_alphas.len() != preset_count {
                        rt.slot_alphas.resize(preset_count, 1.0);
                    }

                    let cel_active = rt.celebrate_id.is_some() && now < rt.celebrate_until;
                    let nod_on = now < rt.nod_until;
                    let blend = if reduced {
                        1.0
                    } else {
                        (dt * 11.0).clamp(0.16, 0.42)
                    };

                    for (idx, (preset, _, _)) in prepared_paint.iter().enumerate() {
                        let is_sel = selected_idx == Some(idx);
                        let is_hov = hit == Some(idx);
                        let is_cel = cel_active
                            && rt.celebrate_id.as_deref() == Some(preset.spec.id.as_str());
                        let is_drag = rt.orbit_slot == Some(idx) && rt.orbit.dragging;

                        let (target_scale, target_alpha) = if selected_idx.is_some() {
                            if is_sel {
                                (if is_cel { 1.42 } else { 1.36 }, 1.0)
                            } else if is_drag {
                                (1.12, 1.0)
                            } else if is_hov {
                                (1.02, 0.96)
                            } else {
                                (0.82, 0.50)
                            }
                        } else if is_drag {
                            (1.20, 1.0)
                        } else if is_hov {
                            (1.16, 1.0)
                        } else {
                            (1.0, 0.98)
                        };

                        rt.slot_scales[idx] += (target_scale - rt.slot_scales[idx]) * blend;
                        rt.slot_alphas[idx] += (target_alpha - rt.slot_alphas[idx]) * blend;
                    }

                    // Prefer stage-local pointer when hovering stage, else project global studio cursor
                    // into the horizontally centered stage coordinate space. Track motion recency so a
                    // resting pointer never freezes Bots out of their autonomous looking-around acts.
                    let stage_left = ((rt.root_width - rt.viewport_width) * 0.5).max(0.0);
                    let raw_ptr = rt
                        .cursor_pos
                        .or_else(|| rt.global_cursor.map(|(gx, gy)| (gx - stage_left, gy)));
                    if let Some((px_now, py_now)) = raw_ptr {
                        let moved = match rt.last_ptr_seen {
                            Some((lx, ly)) => (px_now - lx).hypot(py_now - ly) > 2.0,
                            None => true,
                        };
                        if moved {
                            rt.last_ptr_seen = Some((px_now, py_now));
                            rt.last_ptr_move_time = now;
                        }
                    } else {
                        rt.last_ptr_seen = None;
                    }
                    let ptr_fresh = (now - rt.last_ptr_move_time) < 1.35;

                    (
                        rt.scroll_offset.rem_euclid(total_width),
                        rt.viewport_width,
                        raw_ptr,
                        ptr_fresh,
                        hit,
                        rt.celebrate_id.clone(),
                        cel_active,
                        rt.celebrate_start,
                        rt.celebrate_seed,
                        nod_on,
                        rt.cta_hovered,
                        rt.slot_scales.clone(),
                        rt.slot_alphas.clone(),
                        rt.orbit_slot,
                        rt.orbit,
                    )
                });

                let mut p = Painter::new();
                let center_y = ADOPTION_STAGE_HEIGHT * 0.48;
                let shadow_base_y = ADOPTION_STAGE_HEIGHT - 24.0;

                // Cover visible viewport plus 1 slot margin on each side.
                let start_slot =
                    ((scroll_offset - ADOPTION_SLOT_STEP) / ADOPTION_SLOT_STEP).floor() as i32;
                let end_slot = ((scroll_offset + viewport_width + ADOPTION_SLOT_STEP)
                    / ADOPTION_SLOT_STEP)
                    .ceil() as i32;

                let mut visible: Vec<(usize, f32, bool, bool, bool, bool)> =
                    Vec::with_capacity((end_slot - start_slot + 1).max(0) as usize);

                for virtual_slot in start_slot..=end_slot {
                    let idx = virtual_slot.rem_euclid(preset_count as i32) as usize;
                    let cx = (virtual_slot as f32 + 0.5) * ADOPTION_SLOT_STEP - scroll_offset;
                    if cx < -ADOPTION_SLOT_STEP || cx > viewport_width + ADOPTION_SLOT_STEP {
                        continue;
                    }
                    let preset_id = prepared_paint[idx].0.spec.id.as_str();
                    let is_selected = selected_idx == Some(idx);
                    let is_hovered = hovered_idx == Some(idx);
                    let is_celebrating =
                        celebrate_active && celebrate_id.as_deref() == Some(preset_id);
                    let is_orbited = orbit_slot == Some(idx) && orbit.is_active();
                    visible.push((idx, cx, is_selected, is_hovered, is_celebrating, is_orbited));
                }

                // Stable layering: wings -> hovered -> selected hero -> celebrating -> orbited
                visible.sort_by_key(|&(_, _, is_sel, is_hov, is_cel, is_orb)| {
                    if is_orb {
                        5u8
                    } else if is_cel && is_sel {
                        4u8
                    } else if is_sel {
                        3u8
                    } else if is_cel {
                        2u8
                    } else if is_hov {
                        1u8
                    } else {
                        0u8
                    }
                });

                for (idx, cx, is_selected, is_hovered, is_celebrating, is_orbited) in visible {
                    let edge_a = edge_dissolve_alpha(cx, viewport_width);
                    let slot_a = slot_alphas.get(idx).copied().unwrap_or(1.0);
                    let combined_alpha = (edge_a * slot_a).clamp(0.0, 1.0);
                    if combined_alpha <= 0.015 {
                        continue;
                    }

                    let (preset, default_volume, seed) = &prepared_paint[idx];
                    let active_volume: &Arc<AvatarVolume> = if is_selected {
                        custom_vol_paint.as_ref().unwrap_or(default_volume)
                    } else {
                        default_volume
                    };

                    let color = if is_selected {
                        selected_color
                    } else {
                        preset.default_color
                    };
                    let render_pal = AvatarRenderPalette::from_bot_color(color, theme.dark);

                    let motion_state = if is_selected {
                        preview_motion
                    } else {
                        AvatarMotionState::Idle
                    };

                    let mood = if is_celebrating {
                        AvatarMood::Cheering
                    } else if is_selected && cta_hovered && motion_state == AvatarMotionState::Idle
                    {
                        AvatarMood::Eager
                    } else if is_selected && nod_active && motion_state == AvatarMotionState::Idle {
                        AvatarMood::Happy
                    } else if is_hovered && !is_selected {
                        AvatarMood::Eager
                    } else {
                        AvatarMood::Neutral
                    };

                    let gaze = if is_celebrating
                        || (is_orbited && orbit.dragging)
                        || matches!(
                            motion_state,
                            AvatarMotionState::Thinking
                                | AvatarMotionState::Blocked
                                | AvatarMotionState::Paused
                                | AvatarMotionState::Done
                        ) {
                        None
                    } else if is_selected && cta_hovered {
                        // Eagerly glance downward toward the Adopt CTA button.
                        Some(GazeTarget { x: 0.0, y: 0.72 })
                    } else if let Some((mx, my)) = pointer_pos {
                        let dx = mx - cx;
                        let dy = my - center_y;
                        let dist = dx.hypot(dy);
                        if is_hovered {
                            Some(GazeTarget {
                                x: (dx / (ADOPTION_SLOT_STEP * 0.85)).clamp(-0.36, 0.36),
                                y: (dy / (ADOPTION_STAGE_HEIGHT * 0.85)).clamp(-0.32, 0.32),
                            })
                        } else if ptr_fresh && dist > 1.0 {
                            let strength = (dist / (dist + 64.0)).clamp(0.0, 1.0);
                            Some(GazeTarget {
                                x: ((dx / dist) * strength * 0.92).clamp(-1.0, 1.0),
                                y: ((dy / dist) * strength * 0.82).clamp(-1.0, 1.0),
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let (pose_t, pose_seed) = if is_celebrating {
                        ((now - celebrate_start).max(0.0), celebrate_seed)
                    } else {
                        (now, *seed)
                    };
                    let mut pose = compute_pose_with_personality(
                        motion_state,
                        pose_t,
                        pose_seed,
                        mood,
                        gaze,
                        preset.personality,
                        reduced,
                    );

                    // Subtle organic tilt stagger during parade; straightens gently when hero-centered.
                    if !is_selected && !reduced && motion_state == AvatarMotionState::Idle {
                        pose.roll += preset.stage_tilt_bias;
                    }
                    // Extra warm pitch nod while the user types a name.
                    if is_selected && nod_active && !reduced {
                        pose.pitch += 0.14 * ((now * 14.0).sin().abs());
                    }
                    // Apply user press-and-drag 3D perspective orbit.
                    if is_orbited {
                        orbit.apply_to_pose(&mut pose);
                    }

                    let frame = project_frame(active_volume, &pose, render_pal);
                    let scale = slot_scales.get(idx).copied().unwrap_or(1.0);
                    let draw_size = ADOPTION_BASE_AVATAR_SIZE * scale;

                    // Subtle staggered height in parade mode; hero centers calmly on the focal baseline.
                    let y_stagger = if is_selected {
                        0.0
                    } else {
                        preset.stage_y_bias * (if selected_idx.is_some() { 0.6 } else { 1.0 })
                    };
                    let item_cy = center_y + y_stagger;

                    p = p.save().global_alpha(combined_alpha);

                    // Grounded soft shadow that breathes with lift height
                    let lift_factor = ((-pose.offset_y).max(0.0) / 16.0).clamp(0.0, 0.48);
                    let shadow_rx = (draw_size * 0.27) * (1.0 - lift_factor * 0.42);
                    let shadow_ry =
                        (if is_selected { 5.8 } else { 4.2 }) * (1.0 - lift_factor * 0.32);
                    p = p
                        .begin_path()
                        .ellipse(
                            point(px(cx), px(shadow_base_y + y_stagger * 0.25)),
                            size(px(shadow_rx), px(shadow_ry)),
                            radians(0.0),
                            radians(0.0),
                            radians(std::f32::consts::TAU),
                            false,
                        )
                        .close_path()
                        .fill_color(shadow_color)
                        .fill();

                    // Paint volumetric 3D figurine directly on the open canvas (zero box frame)
                    let draw_x = cx - draw_size * 0.5;
                    let draw_y = item_cy - draw_size * 0.5;
                    p = paint_avatar_frame_into(p, &frame, draw_x, draw_y, draw_size, false);

                    p = p.restore().global_alpha(1.0);
                }

                // Soft canvas-matched edge dissolve veil so wide figurines never clip sharply.
                let edge_veil_w = (viewport_width * 0.11).clamp(44.0, 92.0);
                let left_grad = CanvasGradient::linear(
                    point(px(0.0), px(0.0)),
                    point(px(edge_veil_w), px(0.0)),
                )
                .add_color_stop(percentage(0.0), theme.canvas_bg)
                .add_color_stop(percentage(1.0), with_alpha(theme.canvas_bg, 0.0));
                p = p
                    .begin_path()
                    .rect(Bounds::new(
                        point(px(0.0), px(0.0)),
                        size(px(edge_veil_w), px(ADOPTION_STAGE_HEIGHT)),
                    ))
                    .fill_style(left_grad)
                    .fill();

                let right_x = (viewport_width - edge_veil_w).max(0.0);
                let right_grad = CanvasGradient::linear(
                    point(px(right_x), px(0.0)),
                    point(px(viewport_width), px(0.0)),
                )
                .add_color_stop(percentage(0.0), with_alpha(theme.canvas_bg, 0.0))
                .add_color_stop(percentage(1.0), theme.canvas_bg);
                p = p
                    .begin_path()
                    .rect(Bounds::new(
                        point(px(right_x), px(0.0)),
                        size(px(edge_veil_w + 2.0), px(ADOPTION_STAGE_HEIGHT)),
                    ))
                    .fill_style(right_grad)
                    .fill();

                p
            })
            .w_full()
            .h(px(ADOPTION_STAGE_HEIGHT)),
        )
        // Minimal monochrome edge step chevrons
        .child(
            view()
                .absolute()
                .left(px(6.0))
                .top(px((ADOPTION_STAGE_HEIGHT - 32.0) * 0.5))
                .opacity(0.55)
                .hover(|s| s.opacity(1.0))
                .child(icon_btn(
                    icons::chevron_left(),
                    32.0,
                    16.0,
                    theme.fg_secondary,
                    theme.surface_hover,
                    Some(with_alpha(theme.canvas_bg, 0.72)),
                    move || step_by(-1, &presets_prev, &on_select_prev),
                )),
        )
        .child(
            view()
                .absolute()
                .right(px(6.0))
                .top(px((ADOPTION_STAGE_HEIGHT - 32.0) * 0.5))
                .opacity(0.55)
                .hover(|s| s.opacity(1.0))
                .child(icon_btn(
                    icons::chevron_right(),
                    32.0,
                    16.0,
                    theme.fg_secondary,
                    theme.surface_hover,
                    Some(with_alpha(theme.canvas_bg, 0.72)),
                    move || step_by(1, &presets_next, &on_select_next),
                )),
        );

    // Whisper-quiet caption strip beneath the centered showcase stage
    let presets_caption = Arc::clone(&presets);
    let caption_row = view()
        .w_full()
        .h(px(22.0))
        .items_center()
        .justify_center()
        .on_press(|| {})
        .child(dynamic(move || {
            let hovered = carousel.hovered_index.get();
            if let Some(h_idx) = hovered
                && Some(h_idx) != selected_idx
                && let Some(p) = presets_caption.get(h_idx)
            {
                return view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(preset_label(p, locale))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(text("·").text_size(px(12.0)).text_color(theme.fg_muted))
                    .child(
                        text(preset_trait(p, locale))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                    );
            }

            if let Some(whisper) = &pet_whisper {
                return view().child(
                    text(whisper.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                );
            }

            if let Some(sel_idx) = selected_idx
                && let Some(p) = presets_caption.get(sel_idx)
            {
                return view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(preset_label(p, locale))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(text("·").text_size(px(12.0)).text_color(theme.fg_muted))
                    .child(
                        text(preset_trait(p, locale))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                    );
            }

            view().child(
                text(locale.tr(
                    "Drag to rotate 3D · Scroll to browse · Click any Bot to adopt",
                    "按住拖动旋转 3D 视角 · 滚轮浏览 · 点击任意 Bot 开始领养",
                    "按住拖曳旋轉 3D 視角 · 滾輪瀏覽 · 點擊任意 Bot 開始領養",
                ))
                .text_size(px(11.5))
                .text_color(with_alpha(theme.fg_muted, 0.8)),
            )
        }));

    view()
        .w_full()
        .max_w(px(ADOPTION_STAGE_MAX_WIDTH))
        .gap(px(4.0))
        .child(stage_canvas_wrap)
        .child(caption_row)
}

/// Renders the compact interactive horizontal looping 15-preset 3D avatar
/// carousel (used inside the Bot Inspector quick-edit drawer).
#[allow(clippy::too_many_arguments)]
pub fn avatar_preset_carousel(
    selected_preset_id: Option<String>,
    selected_color: BotAvatarColor,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    clock: AvatarLiveClock,
    carousel: AvatarCarouselSignals,
    compact: bool,
    on_select: impl Fn(PresetAvatarSpec) + 'static,
) -> impl IntoElement {
    let presets: Arc<Vec<PresetAvatarSpec>> = Arc::new(gallery_presets());
    let preset_count = presets.len();

    // Warm/resolve cached 3D volumes & seeds once per mount/render.
    let prepared: Arc<Vec<(PresetAvatarSpec, Arc<AvatarVolume>, u32)>> = Arc::new(
        presets
            .iter()
            .cloned()
            .map(|preset| {
                let vol = get_or_build_volume(&preset.spec, DEFAULT_AVATAR_DEPTH);
                let seed = hash_seed(&preset.spec.id);
                (preset, vol, seed)
            })
            .collect(),
    );

    let slot_step = if compact { 68.0_f32 } else { 86.0_f32 };
    let base_avatar_size = if compact { 50.0_f32 } else { 64.0_f32 };
    let strip_height = if compact { 86.0_f32 } else { 108.0_f32 };
    let scroll_speed = if compact { 30.0_f32 } else { 38.0_f32 };
    let total_width = (preset_count as f32 * slot_step).max(slot_step);

    let strip_bg = theme.surface_subtle;
    let shadow_color: Hsla = if theme.dark {
        rgba(0x00000058).into()
    } else {
        rgba(0x0F172A22).into()
    };

    // Header caption bar: updates hovered preset pill independently without rebuilding parent views.
    let presets_caption = Arc::clone(&presets);
    let selected_id_caption = selected_preset_id.clone();
    let header_bar = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(locale.tr("Preset Avatars", "预置形象", "預置形象"))
                        .text_size(px(if compact { 11.0 } else { 11.5 }))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(dynamic(move || {
                    let hovered = carousel.hovered_index.get();
                    let active_preset =
                        hovered
                            .and_then(|idx| presets_caption.get(idx))
                            .or_else(|| {
                                selected_id_caption.as_deref().and_then(|sid| {
                                    presets_caption.iter().find(|p| p.spec.id == sid)
                                })
                            });
                    if let Some(p) = active_preset {
                        let pp = bot_palette(p.default_color, theme.dark);
                        let label = preset_label(p, locale);
                        view()
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(pp.soft_tint)
                            .child(
                                text(label)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(pp.accent),
                            )
                    } else {
                        view()
                    }
                })),
        )
        .child(
            text(if compact {
                locale.tr(
                    "Drag 3D · Scroll · Click",
                    "拖动 3D · 滚轮 · 点击",
                    "拖曳 3D · 滾輪 · 點擊",
                )
            } else {
                locale.tr(
                    "Drag to rotate 3D · Scroll · Click to pick",
                    "按住拖动 3D · 滚轮浏览 · 点击选用",
                    "按住拖曳 3D · 滾輪瀏覽 · 點擊選用",
                )
            })
            .text_size(px(10.5))
            .text_color(theme.fg_muted),
        );

    let on_select = Arc::new(on_select);
    let presets_press = Arc::clone(&presets);
    let on_select_press = Arc::clone(&on_select);
    let prepared_paint = Arc::clone(&prepared);
    let selected_id_paint = selected_preset_id;

    let strip = view()
        .w_full()
        .h(px(strip_height))
        .rounded(px(if compact { 12.0 } else { 14.0 }))
        .bg(strip_bg)
        .border_1()
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .cursor(Cursor::Grab)
        .claim_touches(TouchClaim::on_move().ask(claim_avatar_orbit_drag))
        .keep_touches(true)
        .on_responder_grant(move |ev: &ResponderEvent| {
            let now = clock.peek_time_secs();
            let mx = ev.location.x.0;
            carousel.runtime.with(|rt| {
                rt.hovered = true;
                if let Some(idx) = hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count) {
                    if rt.orbit_slot != Some(idx) {
                        rt.orbit = AvatarOrbitDrag::default();
                    }
                    rt.orbit_slot = Some(idx);
                    rt.orbit
                        .begin_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0, now);
                }
            });
            carousel.trigger_repaint();
        })
        .on_responder_move(move |ev: &ResponderEvent| {
            carousel.runtime.with(|rt| {
                rt.orbit
                    .update_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0);
            });
            carousel.trigger_repaint();
        })
        .on_responder_release(move |ev: &ResponderEvent| {
            let now = clock.peek_time_secs();
            carousel.runtime.with(|rt| {
                rt.orbit.end_drag(ev.gesture.vx, ev.gesture.vy, now);
            });
            carousel.trigger_repaint();
        })
        .on_responder_terminate(move |ev: &ResponderEvent| {
            let now = clock.peek_time_secs();
            carousel.runtime.with(|rt| {
                rt.orbit.end_drag(ev.gesture.vx, ev.gesture.vy, now);
            });
            carousel.trigger_repaint();
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0.max(120.0);
            let changed = carousel.runtime.with(|rt| {
                if (rt.viewport_width - w).abs() > 0.5 {
                    rt.viewport_width = w;
                    true
                } else {
                    false
                }
            });
            if changed {
                carousel.trigger_repaint();
            }
        })
        .on_mouse_enter(move |ev: &MouseEvent| {
            let mx = ev.position.x.0;
            let my = ev.position.y.0;
            let hit = carousel.runtime.with(|rt| {
                rt.hovered = true;
                rt.cursor_pos = Some((mx, my));
                hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count)
            });
            if carousel.hovered_index.with_untracked(|v| *v) != hit {
                carousel.hovered_index.set(hit);
            }
            carousel.trigger_repaint();
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let mx = ev.position.x.0;
            let my = ev.position.y.0;
            let hit = carousel.runtime.with(|rt| {
                rt.hovered = true;
                rt.cursor_pos = Some((mx, my));
                hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count)
            });
            if carousel.hovered_index.with_untracked(|v| *v) != hit {
                carousel.hovered_index.set(hit);
            }
            carousel.trigger_repaint();
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            carousel.runtime.with(|rt| {
                rt.hovered = false;
                rt.cursor_pos = None;
            });
            if carousel.hovered_index.with_untracked(|v| v.is_some()) {
                carousel.hovered_index.set(None);
            }
            carousel.trigger_repaint();
        })
        .on_wheel(move |ev: &WheelEvent| {
            let pts = ev.delta.points(px(34.0));
            let step = carousel_wheel_step(pts.x.0, pts.y.0);
            let mx = ev.position.x.0;
            let my = ev.position.y.0;
            let hit = carousel.runtime.with(|rt| {
                rt.hovered = true;
                rt.cursor_pos = Some((mx, my));
                rt.scroll_offset = (rt.scroll_offset + step).rem_euclid(total_width);
                hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count)
            });
            if carousel.hovered_index.with_untracked(|v| *v) != hit {
                carousel.hovered_index.set(hit);
            }
            carousel.trigger_repaint();
        })
        .on_press(move |ev: &PressEvent| {
            let mx = ev.position.x.0;
            let now = clock.peek_time_secs();
            let chosen = carousel.runtime.with(|rt| {
                if rt.orbit.recently_dragged(now) {
                    return None;
                }
                let idx = hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count)?;
                let preset = presets_press.get(idx)?.clone();
                let salt = hash_seed(&preset.spec.id);
                rt.celebrate_id = Some(preset.spec.id.clone());
                rt.celebrate_start = now;
                rt.celebrate_until = now + 1.85;
                rt.celebrate_seed = pick_next_cheer_seed(rt.celebrate_seed, salt, now);
                Some((idx, preset))
            });
            if let Some((idx, preset)) = chosen {
                carousel.hovered_index.set(Some(idx));
                carousel.trigger_repaint();
                clock.trigger_cheering();
                on_select_press(preset);
            }
        })
        .child(
            canvas(move || {
                let reduced = reduce_motion();
                let now = clock.time_secs();
                let _ = carousel.bump.get();

                // Advance continuous right-to-left scroll when not hovered, and snapshot state.
                let (
                    scroll_offset,
                    viewport_width,
                    cursor_pos,
                    hovered_idx,
                    celebrate_id,
                    celebrate_active,
                    celebrate_start,
                    celebrate_seed,
                    slot_scales,
                    orbit_slot,
                    orbit,
                ) = carousel.runtime.with(|rt| {
                    let dt = if rt.last_time < 0.0 {
                        0.0
                    } else {
                        (now - rt.last_time).clamp(0.0, 0.1)
                    };
                    rt.last_time = now;

                    rt.orbit.step(now, reduced);
                    if !rt.orbit.is_active() {
                        rt.orbit_slot = None;
                    }

                    if !rt.hovered && !rt.orbit.dragging && !reduced && dt > 0.0 {
                        rt.scroll_offset =
                            (rt.scroll_offset + dt * scroll_speed).rem_euclid(total_width);
                    }

                    let hit = rt.cursor_pos.and_then(|(mx, _)| {
                        hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count)
                    });

                    if rt.slot_scales.len() != preset_count {
                        rt.slot_scales.resize(preset_count, 1.0);
                    }
                    let cel_active = rt.celebrate_id.is_some() && now < rt.celebrate_until;
                    let blend = if reduced {
                        1.0
                    } else {
                        (dt * 12.0).clamp(0.18, 0.45)
                    };
                    for (idx, (preset, _, _)) in prepared_paint.iter().enumerate() {
                        let is_cel = cel_active
                            && rt.celebrate_id.as_deref() == Some(preset.spec.id.as_str());
                        let is_hov = hit == Some(idx);
                        let is_drag = rt.orbit_slot == Some(idx) && rt.orbit.dragging;
                        let target = if is_drag {
                            1.18
                        } else if is_cel {
                            1.15
                        } else if is_hov {
                            1.12
                        } else {
                            1.0
                        };
                        rt.slot_scales[idx] += (target - rt.slot_scales[idx]) * blend;
                    }

                    (
                        rt.scroll_offset,
                        rt.viewport_width,
                        rt.cursor_pos,
                        hit,
                        rt.celebrate_id.clone(),
                        cel_active,
                        rt.celebrate_start,
                        rt.celebrate_seed,
                        rt.slot_scales.clone(),
                        rt.orbit_slot,
                        rt.orbit,
                    )
                });

                let mut p = Painter::new();
                let center_y = strip_height * 0.49;
                let shadow_base_y = strip_height - if compact { 12.0 } else { 15.0 };

                // Compute which wrapped indices cover [-slot_step, viewport_width + slot_step].
                let start_slot = ((scroll_offset - slot_step) / slot_step).floor() as i32;
                let end_slot =
                    ((scroll_offset + viewport_width + slot_step) / slot_step).ceil() as i32;

                // Paint non-hovered/non-celebrating figurines first, then hovered/celebrating/orbited on top
                // so excited jumps and 3D drag spins never clip behind neighbors.
                let mut visible: Vec<(usize, f32, bool, bool, bool, bool)> =
                    Vec::with_capacity((end_slot - start_slot + 1).max(0) as usize);

                for virtual_slot in start_slot..=end_slot {
                    let idx = virtual_slot.rem_euclid(preset_count as i32) as usize;
                    let cx = (virtual_slot as f32 + 0.5) * slot_step - scroll_offset;
                    if cx < -slot_step || cx > viewport_width + slot_step {
                        continue;
                    }
                    let preset_id = prepared_paint[idx].0.spec.id.as_str();
                    let is_selected = selected_id_paint.as_deref() == Some(preset_id);
                    let is_celebrating =
                        celebrate_active && celebrate_id.as_deref() == Some(preset_id);
                    let is_hovered = hovered_idx == Some(idx);
                    let is_orbited = orbit_slot == Some(idx) && orbit.is_active();
                    visible.push((idx, cx, is_selected, is_hovered, is_celebrating, is_orbited));
                }

                // Stable layering: regular items -> selected -> hovered -> celebrating -> orbited
                visible.sort_by_key(|&(_, _, is_sel, is_hov, is_cel, is_orb)| {
                    if is_orb {
                        4u8
                    } else if is_cel {
                        3u8
                    } else if is_hov {
                        2u8
                    } else if is_sel {
                        1u8
                    } else {
                        0u8
                    }
                });

                for (idx, cx, is_selected, is_hovered, is_celebrating, is_orbited) in visible {
                    let (preset, volume, seed) = &prepared_paint[idx];
                    let color = if is_selected {
                        selected_color
                    } else {
                        preset.default_color
                    };
                    let ui_pal = bot_palette(color, theme.dark);
                    let render_pal = AvatarRenderPalette::from_bot_color(color, theme.dark);

                    let mood = if is_celebrating {
                        AvatarMood::Cheering
                    } else if is_hovered {
                        AvatarMood::Eager
                    } else {
                        AvatarMood::Neutral
                    };

                    let gaze = if is_celebrating || (is_orbited && orbit.dragging) {
                        None
                    } else if let Some((mx, my)) = cursor_pos {
                        let dx = mx - cx;
                        let dy = my - center_y;
                        let dist = dx.hypot(dy);
                        if is_hovered {
                            // Eagerly faces the user with a gentle subtle follow toward cursor
                            Some(GazeTarget {
                                x: (dx / (slot_step * 0.9)).clamp(-0.32, 0.32),
                                y: (dy / (strip_height * 0.9)).clamp(-0.28, 0.28),
                            })
                        } else if dist > 0.5 {
                            // All other avatars turn and look directly toward the user's cursor!
                            let strength = (dist / (dist + 26.0)).clamp(0.0, 1.0);
                            Some(GazeTarget {
                                x: ((dx / dist) * strength * 1.05).clamp(-1.0, 1.0),
                                y: ((dy / dist) * strength * 0.95).clamp(-1.0, 1.0),
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let (pose_t, pose_seed) = if is_celebrating {
                        ((now - celebrate_start).max(0.0), celebrate_seed)
                    } else {
                        (now, *seed)
                    };
                    let mut pose = compute_pose_with_personality(
                        AvatarMotionState::Idle,
                        pose_t,
                        pose_seed,
                        mood,
                        gaze,
                        preset.personality,
                        reduced,
                    );
                    if is_orbited {
                        orbit.apply_to_pose(&mut pose);
                    }
                    let frame = project_frame(volume, &pose, render_pal);

                    let scale = slot_scales.get(idx).copied().unwrap_or(1.0);
                    let draw_size = base_avatar_size * scale;

                    // Soft spotlight glow behind selected / hovered / cheering figurines
                    if is_celebrating || is_hovered || is_selected {
                        let halo_r = draw_size * if is_celebrating { 0.56 } else { 0.52 };
                        let halo_fill = with_alpha(
                            ui_pal.accent,
                            if is_celebrating {
                                if theme.dark { 0.24 } else { 0.16 }
                            } else if is_hovered {
                                if theme.dark { 0.17 } else { 0.11 }
                            } else if theme.dark {
                                0.13
                            } else {
                                0.09
                            },
                        );
                        p = p
                            .begin_path()
                            .arc(cx, center_y, halo_r, 0.0, std::f32::consts::TAU)
                            .close_path()
                            .fill_color(halo_fill)
                            .fill();

                        if is_selected || is_celebrating {
                            p = p
                                .stroke_color(with_alpha(
                                    ui_pal.accent,
                                    if is_celebrating { 0.72 } else { 0.48 },
                                ))
                                .line_width(1.6)
                                .stroke();
                        }
                    }

                    // Grounded soft ellipse shadow that responds to vertical jump height
                    let lift_factor = ((-pose.offset_y).max(0.0) / 14.0).clamp(0.0, 0.45);
                    let shadow_rx = (base_avatar_size * 0.28) * (1.0 - lift_factor * 0.45);
                    let shadow_ry = (if compact { 3.2 } else { 4.0 }) * (1.0 - lift_factor * 0.35);
                    p = p
                        .begin_path()
                        .ellipse(
                            point(px(cx), px(shadow_base_y)),
                            size(px(shadow_rx), px(shadow_ry)),
                            radians(0.0),
                            radians(0.0),
                            radians(std::f32::consts::TAU),
                            false,
                        )
                        .close_path()
                        .fill_color(shadow_color)
                        .fill();

                    // Paint the volumetric 3D figurine cleanly without a circular card frame
                    let draw_x = cx - draw_size * 0.5;
                    let draw_y = center_y - draw_size * 0.5;
                    p = paint_avatar_frame_into(p, &frame, draw_x, draw_y, draw_size, false);

                    // Subtle active indicator dot underneath the selected preset
                    if is_selected {
                        p = p
                            .begin_path()
                            .arc(
                                cx,
                                strip_height - if compact { 5.0 } else { 6.0 },
                                if compact { 2.4 } else { 2.8 },
                                0.0,
                                std::f32::consts::TAU,
                            )
                            .close_path()
                            .fill_color(ui_pal.accent)
                            .fill();
                    }
                }

                // Soft edge fade masks so avatars glide smoothly in from the right and out left
                let fade_w = if compact { 18.0_f32 } else { 26.0_f32 };
                let left_grad =
                    CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(fade_w), px(0.0)))
                        .add_color_stop(percentage(0.0), strip_bg)
                        .add_color_stop(percentage(1.0), with_alpha(strip_bg, 0.0));
                p = p
                    .begin_path()
                    .rect(Bounds::new(
                        point(px(0.0), px(0.0)),
                        size(px(fade_w), px(strip_height)),
                    ))
                    .fill_style(left_grad)
                    .fill();

                let right_x = (viewport_width - fade_w).max(0.0);
                let right_grad = CanvasGradient::linear(
                    point(px(right_x), px(0.0)),
                    point(px(viewport_width), px(0.0)),
                )
                .add_color_stop(percentage(0.0), with_alpha(strip_bg, 0.0))
                .add_color_stop(percentage(1.0), strip_bg);
                p = p
                    .begin_path()
                    .rect(Bounds::new(
                        point(px(right_x), px(0.0)),
                        size(px(fade_w + 2.0), px(strip_height)),
                    ))
                    .fill_style(right_grad)
                    .fill();

                p
            })
            .w_full()
            .h(px(strip_height)),
        );

    view().w_full().gap(px(6.0)).child(header_bar).child(strip)
}

#[cfg(test)]
mod tests {
    use super::{
        centered_scroll_for_index, edge_dissolve_alpha, hit_test_slot, shortest_wrapped_delta,
    };

    #[test]
    fn circular_hit_test_wraps_seamlessly_right_to_left() {
        let step = 86.0;
        let count = 15;
        assert_eq!(hit_test_slot(10.0, 0.0, step, count), Some(0));
        assert_eq!(hit_test_slot(90.0, 0.0, step, count), Some(1));

        // Advancing scroll_offset by one slot shifts item 1 into x=10 (right-to-left motion).
        assert_eq!(hit_test_slot(10.0, step, step, count), Some(1));
        // Full 15-slot wrap returns seamlessly to item 0.
        assert_eq!(hit_test_slot(10.0, step * 15.0, step, count), Some(0));
        // Wheel scroll backwards past 0 wraps cleanly to item 14.
        assert_eq!(hit_test_slot(10.0, -step * 0.5, step, count), Some(14));
    }

    #[test]
    fn shortest_wrapped_delta_chooses_minimal_path_across_seam() {
        let period = 1500.0;
        // Wrapping forward across seam: 1450 -> 50 should travel +100, not -1400.
        let d1 = shortest_wrapped_delta(1450.0, 50.0, period);
        assert!((d1 - 100.0).abs() < 1e-3, "got {d1}");

        // Wrapping backward across seam: 50 -> 1450 should travel -100, not +1400.
        let d2 = shortest_wrapped_delta(50.0, 1450.0, period);
        assert!((d2 + 100.0).abs() < 1e-3, "got {d2}");
    }

    #[test]
    fn centered_scroll_places_slot_at_exact_viewport_midpoint() {
        let step = 114.0;
        let count = 15;
        let total = count as f32 * step;
        let vw = 840.0;
        let offset = centered_scroll_for_index(3, vw, step, total);
        assert_eq!(hit_test_slot(vw * 0.5, offset, step, count), Some(3));
    }

    #[test]
    fn edge_dissolve_alpha_fades_at_borders_and_stays_opaque_in_center() {
        let vw = 900.0;
        assert!(edge_dissolve_alpha(-12.0, vw) <= 0.01);
        assert!(edge_dissolve_alpha(vw + 12.0, vw) <= 0.01);
        assert!((edge_dissolve_alpha(vw * 0.5, vw) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn pick_next_cheer_seed_varies_without_consecutive_repeats() {
        let mut seen = std::collections::HashSet::new();
        let mut seed = 0u32;
        for step in 0..32 {
            let next = super::pick_next_cheer_seed(seed, 0x1234 + step, step as f32 * 0.37);
            assert_ne!(
                next % super::CHEER_REACTION_COUNT,
                seed % super::CHEER_REACTION_COUNT,
                "consecutive selections should never repeat the exact same reaction"
            );
            seen.insert(next % super::CHEER_REACTION_COUNT);
            seed = next;
        }
        assert!(
            seen.len() >= 4,
            "randomized cheer picker should explore multiple distinct reactions"
        );
    }

    #[test]
    fn carousel_wheel_step_uses_dominant_axis_without_inversion() {
        assert_eq!(super::carousel_wheel_step(0.0, 36.0), 36.0);
        assert_eq!(super::carousel_wheel_step(0.0, -36.0), -36.0);
        assert_eq!(super::carousel_wheel_step(-24.0, 8.0), -24.0);
        assert_eq!(super::carousel_wheel_step(24.0, -8.0), 24.0);
    }
}
