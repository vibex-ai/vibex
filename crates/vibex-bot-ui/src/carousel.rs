//! Interactive horizontal looping 3D preset avatar carousel picker.
//!
//! Renders all 12 curated silhouettes lined up in a single row gliding smoothly
//! from right to left inside one hardware-accelerated NSH `canvas`:
//! - Hovering pauses auto-scrolling and puts the hovered figurine into an eager,
//!   bright-eyed expectant pose (`AvatarMood::Eager`).
//! - Every other figurine in the row smoothly turns its 3D body and eyes toward
//!   the user's cursor in real time.
//! - Scrolling the mouse wheel (or touchpad) while hovered scrubs the circular
//!   lineup seamlessly without scrolling the parent page.
//! - Clicking a figurine selects it (applying both its silhouette and signature
//!   color) and triggers an energetic cheering celebration (`AvatarMood::Cheering`).
//! - Leaving the carousel resumes smooth right-to-left looping scroll.

use std::sync::Arc;

use nsh_core::{canvas::CanvasGradient, prelude::*};
use vibex_core::BotAvatarColor;
use vibex_ui::bot_avatar::{
    AvatarMood, AvatarMotionState, AvatarRenderPalette, DEFAULT_AVATAR_DEPTH, GazeTarget,
    PresetAvatarSpec, compute_pose, gallery_presets, get_or_build_volume, hash_seed, project_frame,
};

use crate::{
    avatar::{AvatarLiveClock, paint_avatar_frame_into},
    bridge::BotSpaceLocale,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

#[derive(Debug, Clone)]
struct CarouselRuntime {
    scroll_offset: f32,
    viewport_width: f32,
    hovered: bool,
    cursor_pos: Option<(f32, f32)>,
    celebrate_id: Option<String>,
    celebrate_until: f32,
    last_time: f32,
    slot_scales: Vec<f32>,
}

impl Default for CarouselRuntime {
    fn default() -> Self {
        Self {
            scroll_offset: 0.0,
            viewport_width: 480.0,
            hovered: false,
            cursor_pos: None,
            celebrate_id: None,
            celebrate_until: 0.0,
            last_time: -1.0,
            slot_scales: vec![1.0; 12],
        }
    }
}

/// Persistent reactive/runtime handle for an interactive preset avatar carousel.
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
            rt.hovered = false;
            rt.cursor_pos = None;
            rt.celebrate_id = None;
            rt.celebrate_until = 0.0;
            rt.slot_scales.fill(1.0);
        });
        self.hovered_index.set(None);
        self.trigger_repaint();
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

fn preset_label(preset: &PresetAvatarSpec, locale: BotSpaceLocale) -> &'static str {
    locale.tr(preset.label_en, preset.label_zh_cn, preset.label_zh_tw)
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

/// Renders the interactive horizontal looping 12-preset 3D avatar carousel.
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
    let prepared: Arc<
        Vec<(
            PresetAvatarSpec,
            Arc<vibex_ui::bot_avatar::AvatarVolume>,
            u32,
        )>,
    > = Arc::new(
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
                    "Hover · Scroll · Click",
                    "悬停 · 滚轮 · 点击",
                    "懸停 · 滾輪 · 點擊",
                )
            } else {
                locale.tr(
                    "Hover to pause · Scroll · Click to pick",
                    "悬停暂停 · 滚轮浏览 · 点击选用",
                    "懸停暫停 · 滾輪瀏覽 · 點擊選用",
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
        .cursor_pointer()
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
            let primary = if pts.x.0.abs() > pts.y.0.abs() {
                pts.x.0
            } else {
                pts.y.0
            };
            // Negative delta (wheel down / swipe left) advances scroll_offset right-to-left.
            let step = -primary;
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
                let idx = hit_test_slot(mx, rt.scroll_offset, slot_step, preset_count)?;
                let preset = presets_press.get(idx)?.clone();
                rt.celebrate_id = Some(preset.spec.id.clone());
                rt.celebrate_until = now + 2.4;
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
                    slot_scales,
                ) = carousel.runtime.with(|rt| {
                    let dt = if rt.last_time < 0.0 {
                        0.0
                    } else {
                        (now - rt.last_time).clamp(0.0, 0.1)
                    };
                    rt.last_time = now;

                    if !rt.hovered && !reduced && dt > 0.0 {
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
                        let target = if is_cel {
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
                        rt.slot_scales.clone(),
                    )
                });

                let mut p = Painter::new();
                let center_y = strip_height * 0.49;
                let shadow_base_y = strip_height - if compact { 12.0 } else { 15.0 };

                // Compute which wrapped indices cover [-slot_step, viewport_width + slot_step].
                let start_slot = ((scroll_offset - slot_step) / slot_step).floor() as i32;
                let end_slot =
                    ((scroll_offset + viewport_width + slot_step) / slot_step).ceil() as i32;

                // Paint non-hovered/non-celebrating figurines first, then hovered/celebrating on top
                // so excited jumps and ribbons never clip behind neighbors.
                let mut visible: Vec<(usize, f32, bool, bool, bool)> =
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
                    visible.push((idx, cx, is_selected, is_hovered, is_celebrating));
                }

                // Stable layering: regular items -> hovered -> celebrating
                visible.sort_by_key(|&(_, _, is_sel, is_hov, is_cel)| {
                    if is_cel {
                        3u8
                    } else if is_hov {
                        2u8
                    } else if is_sel {
                        1u8
                    } else {
                        0u8
                    }
                });

                for (idx, cx, is_selected, is_hovered, is_celebrating) in visible {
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

                    let gaze = if is_celebrating {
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

                    let pose =
                        compute_pose(AvatarMotionState::Idle, now, *seed, mood, gaze, reduced);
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
    use super::hit_test_slot;

    #[test]
    fn circular_hit_test_wraps_seamlessly_right_to_left() {
        let step = 86.0;
        let count = 12;
        assert_eq!(hit_test_slot(10.0, 0.0, step, count), Some(0));
        assert_eq!(hit_test_slot(90.0, 0.0, step, count), Some(1));

        // Advancing scroll_offset by one slot shifts item 1 into x=10 (right-to-left motion).
        assert_eq!(hit_test_slot(10.0, step, step, count), Some(1));
        // Full 12-slot wrap returns seamlessly to item 0.
        assert_eq!(hit_test_slot(10.0, step * 12.0, step, count), Some(0));
        // Wheel scroll backwards past 0 wraps cleanly to item 11.
        assert_eq!(hit_test_slot(10.0, -step * 0.5, step, count), Some(11));
    }
}
