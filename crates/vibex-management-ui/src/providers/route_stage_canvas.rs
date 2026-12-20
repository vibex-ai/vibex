//! Single GPU-accelerated `nsh_core::canvas` live route map for the Gateway
//! Routing tab (`RouteStageCanvas`).
//!
//! Draws three balanced columns in one canvas pass:
//! - Left: active/recent Agents (up to 4)
//! - Center: the Model Gateway hub (with breathing ring when requests are active)
//! - Right: route group / Provider member lanes (up to 10, with refusal shake + tags)
//!
//! Joined by cubic Bezier wires (`28` segments) carrying animated dashed flow
//! (`DASH_PERIOD=8`, `DASH_ON=3`, `FLOW_MS=700`), travelling request dots with
//! a 4-dot trailing wake, waiting pulse (`PULSE_MS=1600`), refusal shake
//! (`SHAKE_MS=450`), and deterministic replay pacing.
//!
//! Demand-driven timer:
//! - `16ms` (~60 FPS) only while a dot travels or a refusal shakes
//! - `66ms` (~15 FPS) while a request waits / ambient pulse breathes
//! - `0ms` (no timer) when idle or when `reduce_motion()` is enabled

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use nsh_core::{
    canvas::{CanvasTextAlign, CanvasTextBaseline},
    prelude::*,
};
use vibex_nsh_ui::{NshLocale, NshTheme, with_alpha};

use crate::bridge::{
    GatewayInflightView, GatewayLiveRequestView, GatewayLiveSlice, ProviderHealthTone,
};

// ── Exact Pacing & Visual Constants (Matched with legacy route_stage.rs) ────

pub const OUT_MS: f64 = 1_300.0;
pub const HOP_MS: f64 = 1_000.0;
pub const HOME_MS: f64 = 1_300.0;
pub const REFUSED_MS: f64 = 1_100.0;
pub const HOLD_MS: f64 = 850.0;
pub const RETRY_MS: f64 = 550.0;
pub const PASS_MS: f64 = 380.0;
pub const MIN_HOLD_MS: f64 = 320.0;
pub const LEAD_MS: f64 = 240.0;
pub const SHAKE_MS: f64 = 450.0;
pub const TAG_MS: f64 = 1_800.0;
pub const PULSE_MS: f64 = 1_600.0;

pub const DASH_PERIOD: f32 = 8.0;
pub const DASH_ON: f32 = 3.0;
pub const FLOW_MS: f64 = 700.0;
pub const BEZIER_SEGMENTS: usize = 28;
pub const MOVING_TICK_MS: u64 = 16;
pub const AMBIENT_TICK_MS: u64 = 66;

const MAX_STAGE_AGENTS: usize = 4;
const MAX_STAGE_LANES: usize = 10;

/// Maximum active diagram span inside the Live Route Stage so ultra-wide
/// viewports keep balanced Bezier curves and legible column spacing.
pub const ROUTE_STAGE_MAX_WIDTH: f32 = 960.0;

/// Minimum height of the Live Route Stage so sparse graphs keep a crisp,
/// balanced aspect ratio instead of collapsing into a thin horizontal strip.
pub const ROUTE_STAGE_MIN_HEIGHT: f32 = 196.0;

/// Pure 3-column geometry computed for the Live Route Stage canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteStageGeometry {
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub stage_w: f32,
    pub origin_x: f32,
    pub pad_x: f32,
    pub side_w: f32,
    pub hub_w: f32,
    pub agent_x: f32,
    pub hub_x: f32,
    pub lane_x: f32,
    pub wire_span: f32,
}

/// Compute aspect-ratio-protected, horizontally centered 3-column geometry for
/// the Live Route Stage canvas.
///
/// Caps the active graph span at [`ROUTE_STAGE_MAX_WIDTH`] and centers it
/// within wider containers so Bezier wires stay crisp and never stretch into
/// ultra-long horizontal lines.
pub fn compute_route_stage_geometry(
    container_width: f32,
    agent_rows: usize,
    lane_rows: usize,
) -> RouteStageGeometry {
    let canvas_w = container_width.max(360.0);
    let stage_w = canvas_w.min(ROUTE_STAGE_MAX_WIDTH);
    let origin_x = ((canvas_w - stage_w) * 0.5).max(0.0);
    let pad_x = if stage_w < 460.0 { 12.0 } else { 20.0 };
    let hub_w = (stage_w * 0.21).clamp(96.0, 168.0);
    let target_gap = (stage_w * 0.11).clamp(32.0, 108.0);
    let side_w = ((stage_w - pad_x * 2.0 - hub_w - target_gap * 2.0) * 0.5).clamp(84.0, 248.0);

    let agent_x = origin_x + pad_x;
    let hub_x = origin_x + (stage_w - hub_w) * 0.5;
    let lane_x = origin_x + stage_w - pad_x - side_w;
    let wire_span = (hub_x - (agent_x + side_w)).max(0.0);

    let rows = lane_rows.max(agent_rows).max(1);
    let rows_h = rows as f32 * 54.0 + 44.0;
    let aspect_floor_h = (stage_w / 4.2).clamp(ROUTE_STAGE_MIN_HEIGHT, 228.0);
    let canvas_h = rows_h
        .max(aspect_floor_h)
        .clamp(ROUTE_STAGE_MIN_HEIGHT, 360.0);

    RouteStageGeometry {
        canvas_w,
        canvas_h,
        stage_w,
        origin_x,
        pad_x,
        side_w,
        hub_w,
        agent_x,
        hub_x,
        lane_x,
        wire_span,
    }
}

/// 2D point used by pure canvas geometry helpers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StagePoint {
    pub x: f32,
    pub y: f32,
}

/// One replay leg along the route graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayLegKind {
    /// Agent -> Gateway -> Lane
    Out { lane: usize },
    /// Waiting at Lane
    Hold { lane: usize },
    /// Lane -> Gateway -> Next Lane
    Hop { from: usize, to: usize },
    /// Lane -> Gateway -> Agent
    Home { lane: usize, ok: bool },
    /// Agent -> Gateway -> Agent (rejected before any upstream)
    Refused,
}

/// One timed interval in a deterministic replay schedule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReplayTimedLeg {
    pub leg: ReplayLegKind,
    pub start_ms: f64,
    pub end_ms: f64,
}

/// Deterministic timeline for replaying a pinned request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReplaySchedule {
    pub legs: Vec<ReplayTimedLeg>,
    pub reveals_ms: Vec<f64>,
    pub total_ms: f64,
}

/// Evaluated position of a replayed dot at elapsed time `t_ms`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReplayDotState {
    Moving { leg: ReplayLegKind, progress: f32 },
    Waiting { lane: usize },
    Settled,
}

/// Smooth sine ease-in-out `(1 - cos(PI * t)) / 2`.
pub fn ease_in_out_sine(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    (1.0 - (PI * c).cos()) * 0.5
}

/// Sample point at parameter `t ∈ [0, 1]` on a cubic Bezier curve.
pub fn sample_cubic_bezier(
    p0: StagePoint,
    c1: StagePoint,
    c2: StagePoint,
    p3: StagePoint,
    t: f32,
) -> StagePoint {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    StagePoint {
        x: uuu * p0.x + 3.0 * uu * t * c1.x + 3.0 * u * tt * c2.x + ttt * p3.x,
        y: uuu * p0.y + 3.0 * uu * t * c1.y + 3.0 * u * tt * c2.y + ttt * p3.y,
    }
}

/// Horizontal shake offset in pixels for a refused lane `elapsed_ms` after refusal.
pub fn shake_offset_px(elapsed_ms: f64) -> f32 {
    const KEYS: [(f64, f32); 6] = [
        (0.0, 0.0),
        (0.2, -5.0),
        (0.4, 4.0),
        (0.6, -2.0),
        (0.8, 1.0),
        (1.0, 0.0),
    ];
    if !(0.0..SHAKE_MS).contains(&elapsed_ms) {
        return 0.0;
    }
    let t = elapsed_ms / SHAKE_MS;
    KEYS.windows(2)
        .find(|pair| t <= pair[1].0)
        .map(|pair| {
            let span = (t - pair[0].0) / (pair[1].0 - pair[0].0);
            pair[0].1 + (pair[1].1 - pair[0].1) * span as f32
        })
        .unwrap_or(0.0)
}

/// Build the deterministic replay schedule for a sequence of lane attempt indices.
pub fn build_replay_schedule(
    lane_indices: &[usize],
    succeeded: bool,
    still: bool,
) -> ReplaySchedule {
    if still {
        return ReplaySchedule {
            legs: Vec::new(),
            reveals_ms: vec![0.0; lane_indices.len()],
            total_ms: 0.0,
        };
    }
    let mut legs = Vec::new();
    let mut reveals_ms = Vec::with_capacity(lane_indices.len());
    let mut at = LEAD_MS;

    let Some(&first_lane) = lane_indices.first() else {
        legs.push(ReplayTimedLeg {
            leg: ReplayLegKind::Refused,
            start_ms: at,
            end_ms: at + REFUSED_MS,
        });
        return ReplaySchedule {
            legs,
            reveals_ms,
            total_ms: at + REFUSED_MS,
        };
    };

    legs.push(ReplayTimedLeg {
        leg: ReplayLegKind::Out { lane: first_lane },
        start_ms: at,
        end_ms: at + OUT_MS,
    });
    at += OUT_MS;

    for (idx, &lane) in lane_indices.iter().enumerate() {
        let next = lane_indices.get(idx + 1).copied();
        let hold_len = if next == Some(lane) {
            RETRY_MS
        } else {
            HOLD_MS
        };
        legs.push(ReplayTimedLeg {
            leg: ReplayLegKind::Hold { lane },
            start_ms: at,
            end_ms: at + hold_len,
        });
        at += hold_len;
        reveals_ms.push(at);

        match next {
            Some(next_lane) if next_lane == lane => {}
            Some(next_lane) => {
                legs.push(ReplayTimedLeg {
                    leg: ReplayLegKind::Hop {
                        from: lane,
                        to: next_lane,
                    },
                    start_ms: at,
                    end_ms: at + HOP_MS,
                });
                at += HOP_MS;
            }
            None => {
                legs.push(ReplayTimedLeg {
                    leg: ReplayLegKind::Home {
                        lane,
                        ok: succeeded,
                    },
                    start_ms: at,
                    end_ms: at + HOME_MS,
                });
                at += HOME_MS;
            }
        }
    }

    ReplaySchedule {
        legs,
        reveals_ms,
        total_ms: at,
    }
}

/// Evaluate where the replayed request dot is at `elapsed_ms`.
pub fn eval_replay_dot(schedule: &ReplaySchedule, elapsed_ms: f64) -> ReplayDotState {
    for timed in &schedule.legs {
        if elapsed_ms < timed.start_ms {
            return ReplayDotState::Waiting { lane: 0 };
        }
        if elapsed_ms < timed.end_ms {
            return match timed.leg {
                ReplayLegKind::Hold { lane } => ReplayDotState::Waiting { lane },
                leg => {
                    let span = (timed.end_ms - timed.start_ms).max(1.0);
                    let progress = ease_in_out_sine(((elapsed_ms - timed.start_ms) / span) as f32);
                    ReplayDotState::Moving { leg, progress }
                }
            };
        }
    }
    ReplayDotState::Settled
}

/// Internal node representation drawn inside the GPU canvas.
#[derive(Clone)]
struct CanvasAgentNode {
    label: String,
    model_label: String,
    hue: Hsla,
    active: bool,
}

#[derive(Clone)]
struct CanvasLaneNode {
    provider_id: String,
    provider_name: String,
    model_id: String,
    verdict_ok: Option<bool>,
    tag: Option<String>,
    waiting: bool,
}

/// Render the single GPU `nsh_core::canvas` live route map.
#[allow(clippy::too_many_arguments)]
pub fn render_route_stage_canvas(
    live: &GatewayLiveSlice,
    local: crate::providers::ProvidersLocalState,
    gateway_name: String,
    gateway_state_label: String,
    gateway_tone: ProviderHealthTone,
    pinned_request: Option<&GatewayLiveRequestView>,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let width_sig = local.route_stage_width;
    let anim_tick = local.route_stage_tick;
    let replay_start_ms = local.route_stage_replay_start_ms;
    let last_replay_key = local.route_stage_last_replay_key;
    let timer_active = local.route_stage_timer_active;

    let still = reduce_motion();
    let now_ms = vibex_core::unix_timestamp_ms();

    let current_replay_key = (live.pinned_request_id.clone(), live.replay_nonce);
    if current_replay_key != last_replay_key.get_untracked() {
        last_replay_key.set(current_replay_key);
        replay_start_ms.set(now_ms);
    }

    // Build stage nodes from either the pinned request (Replay mode) or live inflight/latest request.
    let (agents, lanes, lane_indices, is_replay, replay_succeeded, has_inflight) =
        build_stage_graph(live, pinned_request, locale, theme);

    let schedule = if is_replay {
        build_replay_schedule(&lane_indices, replay_succeeded, still)
    } else {
        ReplaySchedule::default()
    };

    let elapsed_ms = (now_ms - replay_start_ms.get_untracked()).max(0) as f64;
    let replay_state = if is_replay {
        eval_replay_dot(&schedule, elapsed_ms)
    } else {
        ReplayDotState::Settled
    };

    let any_tag_active = is_replay
        && !still
        && schedule
            .reveals_ms
            .iter()
            .any(|rev| elapsed_ms >= *rev && elapsed_ms - *rev < TAG_MS);

    let needs_moving_tick = !still
        && (matches!(replay_state, ReplayDotState::Moving { .. })
            || any_tag_active
            || (is_replay && elapsed_ms < LEAD_MS));
    let needs_ambient_tick =
        !still && (has_inflight || matches!(replay_state, ReplayDotState::Waiting { .. }));

    // Demand-driven animation timer: 16ms when moving, 66ms when waiting/ambient, 0ms idle.
    let desired_interval = if needs_moving_tick {
        Some(MOVING_TICK_MS)
    } else if needs_ambient_tick {
        Some(AMBIENT_TICK_MS)
    } else {
        None
    };

    if let Some(interval_ms) = desired_interval
        && !timer_active.get_untracked()
    {
        timer_active.set(true);
        spawn(async move {
            timer(Duration::from_millis(interval_ms)).await;
            timer_active.set(false);
            anim_tick.set(anim_tick.get_untracked().wrapping_add(1));
        });
    }

    let lane_rows = lanes.len().max(1);
    let agent_rows = agents.len().max(1);
    let initial_geo =
        compute_route_stage_geometry(width_sig.get().max(360.0), agent_rows, lane_rows);
    let canvas_h = initial_geo.canvas_h;

    let hub_accent = match gateway_tone {
        ProviderHealthTone::Pass => theme.success,
        ProviderHealthTone::Warn => theme.warning,
        ProviderHealthTone::Fail => theme.danger,
        ProviderHealthTone::Skipped => theme.info,
        ProviderHealthTone::Unknown => theme.fg_muted,
    };

    let stage_canvas = canvas(move || {
        let _tick = anim_tick.get();
        let geo = compute_route_stage_geometry(width_sig.get().max(360.0), agent_rows, lane_rows);
        let w = geo.canvas_w;
        let h = canvas_h;
        let now = vibex_core::unix_timestamp_ms() as f64;
        let replay_elapsed = (now - replay_start_ms.get_untracked() as f64).max(0.0);
        let dot_state = if is_replay {
            eval_replay_dot(&schedule, replay_elapsed)
        } else {
            ReplayDotState::Settled
        };

        let mut p = Painter::new();

        // Recessed Tier 2 stage fill inside the hairline-framed container
        p = p
            .fill_color(theme.tile_surface)
            .begin_path()
            .round_rect(
                bounds(point(px(0.0), px(0.0)), size(px(w), px(h))),
                px(10.0),
            )
            .fill();

        // Aspect-ratio-protected, centered 3-column geometry
        let hub_w = geo.hub_w;
        let side_w = geo.side_w;
        let agent_x = geo.agent_x;
        let hub_x = geo.hub_x;
        let lane_x = geo.lane_x;

        let hub_h = 64.0_f32;
        let hub_y = (h - hub_h) * 0.5;
        let hub_left = StagePoint {
            x: hub_x,
            y: hub_y + hub_h * 0.5,
        };
        let hub_right = StagePoint {
            x: hub_x + hub_w,
            y: hub_y + hub_h * 0.5,
        };

        // Compute agent & lane centers
        let agent_h = 42.0_f32;
        let agent_pts = distribute_vertical_cards(agents.len(), h, agent_h);
        let lane_h = 42.0_f32;
        let lane_pts = distribute_vertical_cards(lanes.len(), h, lane_h);

        let flow_phase = ((now.rem_euclid(FLOW_MS)) / FLOW_MS) as f32;
        let pulse_phase = ((now.rem_euclid(PULSE_MS)) / PULSE_MS) as f32;

        // ── 1. Wires: Agent -> Hub ───────────────────────────────────────
        for (idx, agent) in agents.iter().enumerate() {
            let y = agent_pts[idx] + agent_h * 0.5;
            let p0 = StagePoint {
                x: agent_x + side_w,
                y,
            };
            let p3 = hub_left;
            let (c1, c2) = horizontal_bezier_controls(p0, p3);

            let is_flowing = !still
                && (has_inflight && agent.active
                    || matches!(
                        dot_state,
                        ReplayDotState::Moving {
                            leg: ReplayLegKind::Out { .. }
                                | ReplayLegKind::Home { .. }
                                | ReplayLegKind::Refused,
                            ..
                        }
                    ));
            let is_lit = agent.active || is_replay;

            let wire_color = if is_lit {
                with_alpha(agent.hue, 0.85)
            } else {
                with_alpha(theme.fg_muted, 0.28)
            };

            p = paint_bezier_wire(
                p,
                p0,
                c1,
                c2,
                p3,
                wire_color,
                if is_lit { 1.8 } else { 1.2 },
                is_flowing,
                flow_phase,
            );
        }

        // ── 2. Wires: Hub -> Lane ────────────────────────────────────────
        let active_hue = agents.first().map(|a| a.hue).unwrap_or(theme.success);

        for (idx, lane) in lanes.iter().enumerate() {
            let y = lane_pts[idx] + lane_h * 0.5;
            let p0 = hub_right;
            let p3 = StagePoint { x: lane_x, y };
            let (c1, c2) = horizontal_bezier_controls(p0, p3);

            let revealed =
                !is_replay
                    || schedule.reveals_ms.iter().enumerate().any(|(si, rev)| {
                        lane_indices.get(si) == Some(&idx) && replay_elapsed >= *rev
                    });

            let wire_color = if revealed && lane.verdict_ok == Some(true) {
                with_alpha(active_hue, 0.9)
            } else if revealed && lane.verdict_ok == Some(false) {
                with_alpha(theme.danger, 0.8)
            } else if lane.waiting
                || matches!(
                    dot_state,
                    ReplayDotState::Waiting { lane: l } if l == idx
                )
            {
                with_alpha(active_hue, 0.85)
            } else {
                with_alpha(theme.fg_muted, 0.28)
            };

            let is_flowing = !still
                && (lane.waiting
                    || matches!(
                        dot_state,
                        ReplayDotState::Waiting { lane: l } if l == idx
                    )
                    || matches!(
                        dot_state,
                        ReplayDotState::Moving { leg, .. }
                            if leg_touches_lane(leg, idx)
                    ));

            p = paint_bezier_wire(
                p,
                p0,
                c1,
                c2,
                p3,
                wire_color,
                if is_flowing || (revealed && lane.verdict_ok.is_some()) {
                    1.8
                } else {
                    1.2
                },
                is_flowing,
                flow_phase,
            );
        }

        // ── 3. Agent Cards (Left) ────────────────────────────────────────
        for (idx, agent) in agents.iter().enumerate() {
            let y = agent_pts[idx];
            let card_bg = if agent.active {
                theme.tinted_surface(agent.hue)
            } else {
                theme.card_surface
            };
            let card_stroke = if agent.active {
                with_alpha(agent.hue, if theme.dark { 0.52 } else { 0.42 })
            } else {
                theme.card_border
            };
            p = p
                .fill_color(card_bg)
                .begin_path()
                .round_rect(
                    bounds(point(px(agent_x), px(y)), size(px(side_w), px(agent_h))),
                    px(8.0),
                )
                .fill()
                .stroke_color(card_stroke)
                .line_width(px(1.0))
                .begin_path()
                .round_rect(
                    bounds(point(px(agent_x), px(y)), size(px(side_w), px(agent_h))),
                    px(8.0),
                )
                .stroke();

            // Colored status dot
            p = p
                .fill_color(agent.hue)
                .begin_path()
                .arc(agent_x + 14.0, y + agent_h * 0.5, 4.0, 0.0, TAU)
                .fill();

            p = p
                .font("12px sans-serif")
                .text_align(CanvasTextAlign::Left)
                .text_baseline(CanvasTextBaseline::Top)
                .fill_color(theme.fg)
                .fill_text(
                    &truncate_canvas_text(&agent.label, 18),
                    agent_x + 25.0,
                    y + 7.0,
                )
                .font("10px monospace")
                .fill_color(theme.fg_muted)
                .fill_text(
                    &truncate_canvas_text(&agent.model_label, 22),
                    agent_x + 25.0,
                    y + 23.0,
                );
        }

        // ── 4. Gateway Hub Card (Center) ─────────────────────────────────
        let hub_busy = has_inflight
            || matches!(
                dot_state,
                ReplayDotState::Moving { .. } | ReplayDotState::Waiting { .. }
            );
        if hub_busy && !still {
            let ring_expand = 3.0 + (pulse_phase * PI).sin() * 4.0;
            let ring_alpha = 0.25 * (1.0 - pulse_phase * 0.6);
            p = p
                .stroke_color(with_alpha(hub_accent, ring_alpha))
                .line_width(px(2.0))
                .begin_path()
                .round_rect(
                    bounds(
                        point(px(hub_x - ring_expand), px(hub_y - ring_expand)),
                        size(px(hub_w + ring_expand * 2.0), px(hub_h + ring_expand * 2.0)),
                    ),
                    px(12.0),
                )
                .stroke();
        }

        let hub_stroke = if hub_busy {
            with_alpha(hub_accent, if theme.dark { 0.62 } else { 0.48 })
        } else {
            theme.card_border
        };
        p = p
            .fill_color(theme.card_surface)
            .begin_path()
            .round_rect(
                bounds(point(px(hub_x), px(hub_y)), size(px(hub_w), px(hub_h))),
                px(10.0),
            )
            .fill()
            .stroke_color(hub_stroke)
            .line_width(px(1.0))
            .begin_path()
            .round_rect(
                bounds(point(px(hub_x), px(hub_y)), size(px(hub_w), px(hub_h))),
                px(10.0),
            )
            .stroke();

        // Hub status dot + label
        p = p
            .fill_color(hub_accent)
            .begin_path()
            .arc(hub_x + hub_w * 0.5, hub_y + 15.0, 4.0, 0.0, TAU)
            .fill()
            .font("12px sans-serif")
            .text_align(CanvasTextAlign::Center)
            .text_baseline(CanvasTextBaseline::Top)
            .fill_color(theme.fg)
            .fill_text(
                &truncate_canvas_text(&gateway_name, 16),
                hub_x + hub_w * 0.5,
                hub_y + 25.0,
            )
            .font("10px sans-serif")
            .fill_color(theme.fg_muted)
            .fill_text(
                &truncate_canvas_text(&gateway_state_label, 18),
                hub_x + hub_w * 0.5,
                hub_y + 42.0,
            );

        // ── 5. Member Lane Cards (Right) ─────────────────────────────────
        for (idx, lane) in lanes.iter().enumerate() {
            let y = lane_pts[idx];
            let mut x_off = 0.0_f32;
            let mut show_tag = false;
            if is_replay && !still {
                for (si, &rev_ms) in schedule.reveals_ms.iter().enumerate() {
                    if lane_indices.get(si) == Some(&idx)
                        && lane.verdict_ok == Some(false)
                        && replay_elapsed >= rev_ms
                    {
                        let since = replay_elapsed - rev_ms;
                        x_off = shake_offset_px(since);
                        if since < TAG_MS {
                            show_tag = true;
                        }
                    }
                }
            } else if lane.verdict_ok == Some(false) {
                show_tag = lane.tag.is_some();
            }

            let lx = lane_x + x_off;
            let (lane_bg, lane_stroke) = if lane.waiting {
                (
                    theme.tinted_surface(active_hue),
                    with_alpha(active_hue, if theme.dark { 0.52 } else { 0.42 }),
                )
            } else if lane.verdict_ok == Some(true) {
                (
                    theme.tinted_surface(theme.success),
                    with_alpha(theme.success, if theme.dark { 0.48 } else { 0.38 }),
                )
            } else if lane.verdict_ok == Some(false) {
                (
                    theme.tinted_surface(theme.danger),
                    with_alpha(theme.danger, if theme.dark { 0.48 } else { 0.38 }),
                )
            } else {
                (theme.card_surface, theme.card_border)
            };

            p = p
                .fill_color(lane_bg)
                .begin_path()
                .round_rect(
                    bounds(point(px(lx), px(y)), size(px(side_w), px(lane_h))),
                    px(8.0),
                )
                .fill()
                .stroke_color(lane_stroke)
                .line_width(px(1.0))
                .begin_path()
                .round_rect(
                    bounds(point(px(lx), px(y)), size(px(side_w), px(lane_h))),
                    px(8.0),
                )
                .stroke();

            let dot_color = match lane.verdict_ok {
                Some(true) => theme.success,
                Some(false) => theme.danger,
                None if lane.waiting => active_hue,
                None => theme.fg_muted,
            };
            p = p
                .fill_color(dot_color)
                .begin_path()
                .arc(lx + 14.0, y + lane_h * 0.5, 4.0, 0.0, TAU)
                .fill();

            p = p
                .font("12px sans-serif")
                .text_align(CanvasTextAlign::Left)
                .text_baseline(CanvasTextBaseline::Top)
                .fill_color(theme.fg)
                .fill_text(
                    &truncate_canvas_text(&lane.provider_name, 18),
                    lx + 25.0,
                    y + 7.0,
                )
                .font("10px monospace")
                .fill_color(theme.fg_muted)
                .fill_text(
                    &truncate_canvas_text(&lane.model_id, 22),
                    lx + 25.0,
                    y + 23.0,
                );

            // Refusal reason tag pill
            if show_tag && let Some(tag_text) = lane.tag.as_deref() {
                let tag_label = truncate_canvas_text(tag_text, 14);
                let tag_w = (tag_label.chars().count() as f32 * 6.2 + 12.0).clamp(44.0, 100.0);
                let tag_x = lx + side_w - tag_w - 6.0;
                let tag_y = y + 4.0;
                p = p
                    .fill_color(with_alpha(theme.danger, 0.2))
                    .begin_path()
                    .round_rect(
                        bounds(point(px(tag_x), px(tag_y)), size(px(tag_w), px(15.0))),
                        px(4.0),
                    )
                    .fill()
                    .font("9.5px sans-serif")
                    .text_align(CanvasTextAlign::Center)
                    .text_baseline(CanvasTextBaseline::Middle)
                    .fill_color(theme.danger)
                    .fill_text(&tag_label, tag_x + tag_w * 0.5, tag_y + 7.5);
            }
        }

        // ── 6. Animated Request Dots & 4-Dot Trailing Wake ───────────────
        if !still {
            let agent0_pt = StagePoint {
                x: agent_x + side_w,
                y: agent_pts.first().copied().unwrap_or(h * 0.5) + agent_h * 0.5,
            };

            match dot_state {
                ReplayDotState::Moving { leg, progress } => {
                    p = paint_leg_dot_with_wake(
                        p,
                        leg,
                        progress,
                        agent0_pt,
                        hub_left,
                        hub_right,
                        lane_x,
                        lane_h,
                        &lane_pts,
                        active_hue,
                        theme.danger,
                    );
                }
                ReplayDotState::Waiting { lane } if lane < lane_pts.len() => {
                    let pt = StagePoint {
                        x: lane_x + 14.0,
                        y: lane_pts[lane] + lane_h * 0.5,
                    };
                    p = paint_waiting_pulse(p, pt, active_hue, pulse_phase);
                }
                _ => {}
            }

            // Live inflight pulses on waiting lanes
            if !is_replay && has_inflight {
                for (idx, lane) in lanes.iter().enumerate() {
                    if lane.waiting {
                        let pt = StagePoint {
                            x: lane_x + 14.0,
                            y: lane_pts[idx] + lane_h * 0.5,
                        };
                        p = paint_waiting_pulse(p, pt, active_hue, pulse_phase);
                    }
                }
            }
        }

        p
    })
    .w_full()
    .h(px(canvas_h));

    let width_layout = width_sig;
    view()
        .w_full()
        .h(px(canvas_h))
        .rounded(px(10.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border)
        .overflow_hidden()
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            if w > 0.0 && (width_layout.get_untracked() - w).abs() > 0.5 {
                width_layout.set(w);
            }
        })
        .child(stage_canvas)
        .into_element()
}

// ── Graph Extraction & Canvas Drawing Helpers ───────────────────────────────

fn build_stage_graph(
    live: &GatewayLiveSlice,
    pinned_request: Option<&GatewayLiveRequestView>,
    locale: NshLocale,
    theme: NshTheme,
) -> (
    Vec<CanvasAgentNode>,
    Vec<CanvasLaneNode>,
    Vec<usize>,
    bool,
    bool,
    bool,
) {
    let mut agents = Vec::new();
    let mut lanes: Vec<CanvasLaneNode> = Vec::new();
    let mut lane_indices = Vec::new();

    if let Some(req) = pinned_request {
        agents.push(CanvasAgentNode {
            label: req.agent_label.clone(),
            model_label: req.requested_model_label.clone(),
            hue: agent_hue(&req.agent_id, theme),
            active: true,
        });

        for attempt in &req.attempts {
            let idx = if let Some(pos) = lanes.iter().position(|l| {
                l.provider_id == attempt.provider_id && l.model_id == attempt.model_id
            }) {
                pos
            } else if lanes.len() < MAX_STAGE_LANES {
                lanes.push(CanvasLaneNode {
                    provider_id: attempt.provider_id.clone(),
                    provider_name: attempt.provider_name.clone(),
                    model_id: attempt.model_id.clone(),
                    verdict_ok: Some(attempt.succeeded),
                    tag: attempt.failure_tag.clone().or_else(|| {
                        attempt
                            .status
                            .filter(|_| !attempt.succeeded)
                            .map(|s| format!("HTTP {s}"))
                    }),
                    waiting: false,
                });
                lanes.len() - 1
            } else {
                continue;
            };
            if attempt.succeeded {
                lanes[idx].verdict_ok = Some(true);
            }
            lane_indices.push(idx);
        }

        if lanes.is_empty() && !req.answered_provider_name.is_empty() {
            lanes.push(CanvasLaneNode {
                provider_id: req.answered_provider_id.clone().unwrap_or_default(),
                provider_name: req.answered_provider_name.clone(),
                model_id: req.answered_model_id.clone(),
                verdict_ok: Some(req.succeeded),
                tag: req
                    .status
                    .filter(|_| !req.succeeded)
                    .map(|s| format!("HTTP {s}")),
                waiting: false,
            });
            lane_indices.push(0);
        }

        return (agents, lanes, lane_indices, true, req.succeeded, false);
    }

    // Live mode: show currently inflight requests, else settle on the most recent completed request.
    if !live.inflight.is_empty() {
        for flight in live.inflight.iter().take(MAX_STAGE_AGENTS) {
            push_inflight_nodes(flight, &mut agents, &mut lanes, theme);
        }
        return (agents, lanes, lane_indices, false, true, true);
    }

    if let Some(latest) = live.requests.first() {
        agents.push(CanvasAgentNode {
            label: latest.agent_label.clone(),
            model_label: latest.requested_model_label.clone(),
            hue: agent_hue(&latest.agent_id, theme),
            active: false,
        });
        for attempt in latest.attempts.iter().take(MAX_STAGE_LANES) {
            if !lanes
                .iter()
                .any(|l| l.provider_id == attempt.provider_id && l.model_id == attempt.model_id)
            {
                lanes.push(CanvasLaneNode {
                    provider_id: attempt.provider_id.clone(),
                    provider_name: attempt.provider_name.clone(),
                    model_id: attempt.model_id.clone(),
                    verdict_ok: Some(attempt.succeeded),
                    tag: attempt.failure_tag.clone(),
                    waiting: false,
                });
            }
        }
        if lanes.is_empty() && !latest.answered_provider_name.is_empty() {
            lanes.push(CanvasLaneNode {
                provider_id: latest.answered_provider_id.clone().unwrap_or_default(),
                provider_name: latest.answered_provider_name.clone(),
                model_id: latest.answered_model_id.clone(),
                verdict_ok: Some(latest.succeeded),
                tag: None,
                waiting: false,
            });
        }
        return (agents, lanes, lane_indices, false, latest.succeeded, false);
    }

    // Idle empty placeholder nodes so the 3-column topology still reads clearly.
    agents.push(CanvasAgentNode {
        label: locale.tr("Agents", "Agent", "Agent").to_string(),
        model_label: locale.tr("Idle", "空闲", "閒置").to_string(),
        hue: theme.fg_muted,
        active: false,
    });
    lanes.push(CanvasLaneNode {
        provider_id: String::new(),
        provider_name: locale.tr("Providers", "供应商", "供應商").to_string(),
        model_id: locale
            .tr("Waiting for requests", "等待请求", "等待請求")
            .to_string(),
        verdict_ok: None,
        tag: None,
        waiting: false,
    });

    (agents, lanes, lane_indices, false, false, false)
}

fn push_inflight_nodes(
    flight: &GatewayInflightView,
    agents: &mut Vec<CanvasAgentNode>,
    lanes: &mut Vec<CanvasLaneNode>,
    theme: NshTheme,
) {
    if !agents.iter().any(|a| a.label == flight.agent_label) && agents.len() < MAX_STAGE_AGENTS {
        agents.push(CanvasAgentNode {
            label: flight.agent_label.clone(),
            model_label: flight.requested_model_label.clone(),
            hue: agent_hue(&flight.agent_id, theme),
            active: true,
        });
    }
    for failed_id in &flight.failed_provider_ids {
        if !lanes.iter().any(|l| l.provider_id == *failed_id) && lanes.len() < MAX_STAGE_LANES {
            lanes.push(CanvasLaneNode {
                provider_id: failed_id.clone(),
                provider_name: failed_id.clone(),
                model_id: flight.requested_model_label.clone(),
                verdict_ok: Some(false),
                tag: Some("Failover".to_string()),
                waiting: false,
            });
        }
    }
    if let Some(existing) = lanes
        .iter_mut()
        .find(|l| l.provider_id == flight.provider_id)
    {
        existing.waiting = true;
    } else if lanes.len() < MAX_STAGE_LANES {
        lanes.push(CanvasLaneNode {
            provider_id: flight.provider_id.clone(),
            provider_name: flight.provider_name.clone(),
            model_id: flight.requested_model_label.clone(),
            verdict_ok: None,
            tag: None,
            waiting: true,
        });
    }
}

fn agent_hue(agent_id: &str, theme: NshTheme) -> Hsla {
    let mut hash: u32 = 2166136261;
    for b in agent_id.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    match hash % 4 {
        0 => theme.success,
        1 => theme.primary,
        2 => theme.info,
        _ => theme.warning,
    }
}

fn distribute_vertical_cards(count: usize, total_h: f32, card_h: f32) -> Vec<f32> {
    if count == 0 {
        return Vec::new();
    }
    let gap = 10.0_f32;
    let stack_h = count as f32 * card_h + (count.saturating_sub(1)) as f32 * gap;
    let start_y = ((total_h - stack_h) * 0.5).max(12.0);
    (0..count)
        .map(|i| start_y + i as f32 * (card_h + gap))
        .collect()
}

fn horizontal_bezier_controls(p0: StagePoint, p3: StagePoint) -> (StagePoint, StagePoint) {
    let dx = (p3.x - p0.x) * 0.45;
    (
        StagePoint {
            x: p0.x + dx,
            y: p0.y,
        },
        StagePoint {
            x: p3.x - dx,
            y: p3.y,
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_bezier_wire(
    mut p: Painter,
    p0: StagePoint,
    c1: StagePoint,
    c2: StagePoint,
    p3: StagePoint,
    color: Hsla,
    width: f32,
    flowing: bool,
    flow_phase: f32,
) -> Painter {
    p = p
        .save()
        .begin_path()
        .stroke_color(color)
        .line_width(px(width));
    if flowing {
        let gap = (DASH_PERIOD - DASH_ON).max(1.0);
        p = p.line_dash(&[px(DASH_ON), px(gap)]);
        let offset_t = flow_phase * 0.04;
        let start = sample_cubic_bezier(p0, c1, c2, p3, offset_t);
        p = p.move_to(start.x, start.y);
        for seg in 1..=BEZIER_SEGMENTS {
            let t = (seg as f32 / BEZIER_SEGMENTS as f32 + offset_t).min(1.0);
            let pt = sample_cubic_bezier(p0, c1, c2, p3, t);
            p = p.line_to(pt.x, pt.y);
        }
    } else {
        p = p.move_to(p0.x, p0.y);
        for seg in 1..=BEZIER_SEGMENTS {
            let t = seg as f32 / BEZIER_SEGMENTS as f32;
            let pt = sample_cubic_bezier(p0, c1, c2, p3, t);
            p = p.line_to(pt.x, pt.y);
        }
    }
    p.stroke().restore()
}

fn leg_touches_lane(leg: ReplayLegKind, lane_idx: usize) -> bool {
    match leg {
        ReplayLegKind::Out { lane }
        | ReplayLegKind::Hold { lane }
        | ReplayLegKind::Home { lane, .. } => lane == lane_idx,
        ReplayLegKind::Hop { from, to } => from == lane_idx || to == lane_idx,
        ReplayLegKind::Refused => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_leg_dot_with_wake(
    mut p: Painter,
    leg: ReplayLegKind,
    progress: f32,
    agent_pt: StagePoint,
    hub_left: StagePoint,
    hub_right: StagePoint,
    lane_x: f32,
    lane_h: f32,
    lane_pts: &[f32],
    hue: Hsla,
    danger: Hsla,
) -> Painter {
    let lane_pt = |idx: usize| -> StagePoint {
        let y = lane_pts
            .get(idx)
            .copied()
            .unwrap_or(hub_right.y - lane_h * 0.5)
            + lane_h * 0.5;
        StagePoint { x: lane_x, y }
    };

    let sample_at = |t: f32| -> StagePoint {
        let t = t.clamp(0.0, 1.0);
        match leg {
            ReplayLegKind::Out { lane } => {
                if t < 0.5 {
                    let u = t * 2.0;
                    let (c1, c2) = horizontal_bezier_controls(agent_pt, hub_left);
                    sample_cubic_bezier(agent_pt, c1, c2, hub_left, u)
                } else {
                    let u = (t - 0.5) * 2.0;
                    let target = lane_pt(lane);
                    let (c1, c2) = horizontal_bezier_controls(hub_right, target);
                    sample_cubic_bezier(hub_right, c1, c2, target, u)
                }
            }
            ReplayLegKind::Hop { from, to } => {
                if t < 0.5 {
                    let u = t * 2.0;
                    let src = lane_pt(from);
                    let (c1, c2) = horizontal_bezier_controls(hub_right, src);
                    sample_cubic_bezier(src, c2, c1, hub_right, u)
                } else {
                    let u = (t - 0.5) * 2.0;
                    let dst = lane_pt(to);
                    let (c1, c2) = horizontal_bezier_controls(hub_right, dst);
                    sample_cubic_bezier(hub_right, c1, c2, dst, u)
                }
            }
            ReplayLegKind::Home { lane, .. } => {
                if t < 0.5 {
                    let u = t * 2.0;
                    let src = lane_pt(lane);
                    let (c1, c2) = horizontal_bezier_controls(hub_right, src);
                    sample_cubic_bezier(src, c2, c1, hub_right, u)
                } else {
                    let u = (t - 0.5) * 2.0;
                    let (c1, c2) = horizontal_bezier_controls(agent_pt, hub_left);
                    sample_cubic_bezier(hub_left, c2, c1, agent_pt, u)
                }
            }
            ReplayLegKind::Refused => {
                let (c1, c2) = horizontal_bezier_controls(agent_pt, hub_left);
                if t < 0.5 {
                    sample_cubic_bezier(agent_pt, c1, c2, hub_left, t * 2.0)
                } else {
                    sample_cubic_bezier(hub_left, c2, c1, agent_pt, (t - 0.5) * 2.0)
                }
            }
            ReplayLegKind::Hold { lane } => lane_pt(lane),
        }
    };

    let dot_color = match leg {
        ReplayLegKind::Home { ok: false, .. } | ReplayLegKind::Refused => danger,
        _ => hue,
    };

    // 4-dot trailing wake behind head
    for step in (1..=4).rev() {
        let trail_t = (progress - step as f32 * 0.032).max(0.0);
        let pt = sample_at(trail_t);
        let alpha = 0.52 - step as f32 * 0.1;
        let radius = 3.8 - step as f32 * 0.55;
        p = p
            .fill_color(with_alpha(dot_color, alpha.max(0.08)))
            .begin_path()
            .arc(pt.x, pt.y, radius.max(1.2), 0.0, TAU)
            .fill();
    }

    // Head dot (solid outgoing, ring when returning home with answer)
    let head = sample_at(progress);
    if matches!(leg, ReplayLegKind::Home { ok: true, .. }) {
        p = p
            .stroke_color(dot_color)
            .line_width(px(2.2))
            .begin_path()
            .arc(head.x, head.y, 4.6, 0.0, TAU)
            .stroke();
    } else {
        p = p
            .fill_color(dot_color)
            .begin_path()
            .arc(head.x, head.y, 4.4, 0.0, TAU)
            .fill();
    }
    p
}

fn paint_waiting_pulse(mut p: Painter, pt: StagePoint, hue: Hsla, pulse_phase: f32) -> Painter {
    let radius = 4.0 + pulse_phase * 8.0;
    let alpha = (1.0 - pulse_phase) * 0.55;
    p = p
        .stroke_color(with_alpha(hue, alpha))
        .line_width(px(1.6))
        .begin_path()
        .arc(pt.x, pt.y, radius, 0.0, TAU)
        .stroke();
    p
}

fn truncate_canvas_text(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
