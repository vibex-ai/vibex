//! Deterministic state-driven motion engine for procedural 3D bot avatars.
//!
//! Computes 3D rotation (yaw, pitch, roll), vertical lift, squash & stretch,
//! natural blinking (including occasional double-blinks), gaze tracking,
//! eye-shape morphing, orbiting ribbons, and volumetric state marks.

use std::f32::consts::{PI, TAU};

use vibex_core::BotExpressionState;

/// High-level procedural animation state driving the avatar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvatarMotionState {
    Idle,
    Thinking,
    Working,
    Waiting,
    Blocked,
    Paused,
    Done,
}

impl From<BotExpressionState> for AvatarMotionState {
    fn from(value: BotExpressionState) -> Self {
        match value {
            BotExpressionState::Idle => Self::Idle,
            BotExpressionState::Working => Self::Working,
            BotExpressionState::NeedsYou => Self::Blocked,
            BotExpressionState::Waiting => Self::Waiting,
            BotExpressionState::Paused => Self::Paused,
            BotExpressionState::Celebration => Self::Done,
        }
    }
}

/// Optional emotional accent layered over the current motion state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AvatarMood {
    #[default]
    Neutral,
    Happy,
    /// Bright-eyed expectant anticipation (e.g. when hovered in the avatar picker).
    Eager,
    /// Joyful cheering bounce with arched eyes and celebratory ribbons (e.g. on selection).
    Cheering,
}

/// External pointer/focus gaze override in normalized `-1.0..=1.0` coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GazeTarget {
    pub x: f32,
    pub y: f32,
}

/// Morph weights controlling eye silhouette rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EyeLook {
    /// `0.0` = open, `1.0` = fully blinked closed.
    pub blink: f32,
    /// `0.0` = neutral, `1.0` = happy upward arch (`^ ^`).
    pub arc: f32,
    /// `0.0` = open round/pill, `1.0` = narrowed waiting slit.
    pub slit: f32,
    /// `0.0` = awake, `1.0` = serene downward closed curve (`u u`).
    pub closed: f32,
    /// `0.0` = normal, `1.0` = bright widened expectant sparkle.
    pub perk: f32,
}

impl Default for EyeLook {
    fn default() -> Self {
        Self {
            blink: 0.0,
            arc: 0.0,
            slit: 0.0,
            closed: 0.0,
            perk: 0.0,
        }
    }
}

/// Parametric orbiting ribbon arc in 3D space around the avatar pivot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitRibbon {
    /// Orbit radius in viewBox units.
    pub radius: f32,
    /// Orbital plane tilt around X (radians).
    pub tilt_x: f32,
    /// Orbital plane tilt around Z (radians).
    pub tilt_z: f32,
    /// Leading azimuth angle along the orbit (radians).
    pub start_angle: f32,
    /// Angular arc span (radians).
    pub sweep_angle: f32,
    /// Stroke thickness in viewBox units.
    pub thickness: f32,
    /// Opacity factor in `0.0..=1.0`.
    pub opacity: f32,
    /// Palette band index (`0..3`) for multi-tone variation.
    pub color_band: u8,
}

/// Volumetric state-indicator mark (shown when body yields in `Thinking` or `Blocked`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StateMarkPose {
    None,
    /// Three hopping volumetric dots (`Thinking`).
    Dots {
        /// Visibility weight in `0.0..=1.0`.
        opacity: f32,
        /// Per-dot vertical hop offset in viewBox units.
        hop_y: [f32; 3],
        /// Per-dot uniform scale.
        scales: [f32; 3],
    },
    /// Hopping & shaking volumetric exclamation mark (`NeedsYou` / `Blocked`).
    Exclamation {
        /// Visibility weight in `0.0..=1.0`.
        opacity: f32,
        /// Stem & dot vertical offset.
        hop_y: f32,
        /// Horizontal urgency shake.
        shake_x: f32,
        /// Tilt angle (radians).
        roll: f32,
        /// Uniform scale pulse.
        scale: f32,
    },
}

/// Complete deterministic pose evaluated at a specific timestamp.
#[derive(Debug, Clone, PartialEq)]
pub struct AvatarPose {
    /// Body yaw around Y axis (radians; positive turns right).
    pub yaw: f32,
    /// Body pitch around X axis (radians; positive nods downward).
    pub pitch: f32,
    /// Body roll around Z axis (radians; positive tilts clockwise).
    pub roll: f32,
    /// Horizontal translation offset (viewBox units).
    pub offset_x: f32,
    /// Vertical translation offset (viewBox units; negative lifts up).
    pub offset_y: f32,
    /// Horizontal squash/stretch multiplier.
    pub scale_x: f32,
    /// Vertical squash/stretch multiplier.
    pub scale_y: f32,
    /// Body visibility scale (`0.0` when yielded to a state mark, `1.0` normally).
    pub body_presence: f32,
    /// Normalized gaze offset in `-1.0..=1.0`.
    pub gaze: [f32; 2],
    /// Eye morph & blink state.
    pub eyes: EyeLook,
    /// Orbiting 3D ribbons (for `Working` sweeps and `Done` celebration cage).
    pub ribbons: Vec<OrbitRibbon>,
    /// Volumetric state mark when body yields (`Thinking` / `Blocked`).
    pub mark: StateMarkPose,
}

impl Default for AvatarPose {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            body_presence: 1.0,
            gaze: [0.0, 0.0],
            eyes: EyeLook::default(),
            ribbons: Vec::new(),
            mark: StateMarkPose::None,
        }
    }
}

/// Computes a deterministic 32-bit seed from any identifier (bot id, name, etc.).
pub fn hash_seed(input: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for b in input.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Deterministic pseudo-random value in `0.0..1.0` for `(seed, step)`.
#[inline]
pub fn hash_noise(seed: u32, step: u32) -> f32 {
    let mut x = seed.wrapping_add(step.wrapping_mul(0x9E37_79B9));
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_216.0
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Deterministic natural blink envelope (`0.0` = open, `1.0` = closed) with
/// realistic irregular intervals and occasional double-blinks.
pub fn compute_blink(time_secs: f32, seed: u32) -> f32 {
    let slot_dur = 3.8_f32;
    let t = time_secs.max(0.0);
    let slot = (t / slot_dur).floor() as u32;
    let local = t - slot as f32 * slot_dur;

    let trigger = 0.7 + hash_noise(seed ^ 0xA51F, slot) * 2.1;
    let blink_dur = 0.16_f32;
    let double_blink = hash_noise(seed ^ 0x51C3, slot) > 0.78;

    let pulse = |dt: f32| -> f32 {
        if dt < 0.0 || dt > blink_dur {
            return 0.0;
        }
        let u = dt / blink_dur;
        if u < 0.42 {
            smoothstep(0.0, 0.42, u)
        } else {
            1.0 - smoothstep(0.42, 1.0, u)
        }
    };

    let b1 = pulse(local - trigger);
    let b2 = if double_blink {
        pulse(local - (trigger + 0.24))
    } else {
        0.0
    };
    b1.max(b2)
}

/// Computes the avatar pose at `time_secs` for a given state, mood, and seed.
///
/// When `reduced_motion` is `true`, returns a crisp static canonical pose for
/// the requested state with zero continuous oscillation.
pub fn compute_pose(
    state: AvatarMotionState,
    time_secs: f32,
    seed: u32,
    mood: AvatarMood,
    gaze_override: Option<GazeTarget>,
    reduced_motion: bool,
) -> AvatarPose {
    if reduced_motion {
        return compute_static_pose(state, mood, gaze_override);
    }

    let phase = hash_noise(seed, 0) * TAU;
    let t = time_secs.max(0.0);

    let mut pose = match state {
        AvatarMotionState::Idle => compute_idle_pose(t, phase, seed),
        AvatarMotionState::Thinking => compute_thinking_pose(t),
        AvatarMotionState::Working => compute_working_pose(t, phase, seed),
        AvatarMotionState::Waiting => compute_waiting_pose(t, phase, seed),
        AvatarMotionState::Blocked => compute_blocked_pose(t),
        AvatarMotionState::Paused => compute_paused_pose(t, phase),
        AvatarMotionState::Done => compute_done_pose(t, phase),
    };

    if !matches!(
        state,
        AvatarMotionState::Blocked | AvatarMotionState::Thinking | AvatarMotionState::Paused
    ) {
        match mood {
            AvatarMood::Neutral => {}
            AvatarMood::Happy => {
                pose.eyes.arc = pose.eyes.arc.max(0.95);
                pose.eyes.slit *= 0.2;
                pose.offset_y -= 1.2 * (t * 5.2).sin().abs();
            }
            AvatarMood::Eager => {
                // Perked-up expectant bounce, bright wide eyes, curious playful head wiggle
                let pulse = (t * 6.2 + phase).sin();
                let bounce = pulse.abs();
                pose.offset_y = -2.2 - bounce * 2.4;
                pose.pitch = -0.10 + (t * 3.1 + phase).sin() * 0.035;
                pose.roll = (t * 4.6 + phase).sin() * 0.085;
                pose.yaw *= 0.45;
                pose.scale_x = 1.0 - bounce * 0.028;
                pose.scale_y = 1.03 + bounce * 0.04;
                pose.eyes.perk = 1.0;
                pose.eyes.slit = 0.0;
                pose.eyes.blink *= 0.2;
            }
            AvatarMood::Cheering => {
                // Joyful rhythmic cheering hops, happy arched eyes, celebratory twist & sparkle ribbons
                let hop = (t * 8.4 + phase * 0.35).sin().abs().powf(0.75);
                pose.offset_y = -1.2 - hop * 8.4;
                pose.yaw = (t * 5.4 + phase * 0.35).sin() * 0.44;
                pose.pitch = -0.11 - hop * 0.05;
                pose.roll = (t * 7.8 + phase * 0.35).cos() * 0.14;
                pose.scale_x = 1.04 - hop * 0.085;
                pose.scale_y = 0.94 + hop * 0.125;
                pose.eyes.arc = 1.0;
                pose.eyes.slit = 0.0;
                pose.eyes.blink = 0.0;
                pose.eyes.perk = 0.0;
                if pose.ribbons.is_empty() {
                    pose.ribbons = build_cheer_ribbons(t * 4.4 + phase * 0.3, 0.92);
                }
            }
        }
    }

    if let Some(target) = gaze_override
        && pose.body_presence > 0.4
    {
        let gx = target.x.clamp(-1.0, 1.0);
        let gy = target.y.clamp(-1.0, 1.0);
        pose.gaze[0] = lerp(pose.gaze[0], gx, 0.92);
        pose.gaze[1] = lerp(pose.gaze[1], gy, 0.92);
        pose.yaw = lerp(pose.yaw, gx * 0.28, 0.78);
        pose.pitch = lerp(pose.pitch, gy * 0.18, 0.78);
    }

    pose
}

/// Static canonical pose for reduced-motion mode or single-frame SVG export.
pub fn compute_static_pose(
    state: AvatarMotionState,
    mood: AvatarMood,
    gaze_override: Option<GazeTarget>,
) -> AvatarPose {
    let mut pose = match state {
        AvatarMotionState::Idle => AvatarPose {
            yaw: -0.07,
            pitch: -0.02,
            roll: -0.015,
            ..AvatarPose::default()
        },
        AvatarMotionState::Thinking => AvatarPose {
            body_presence: 0.0,
            mark: StateMarkPose::Dots {
                opacity: 1.0,
                hop_y: [0.0, -3.2, 0.0],
                scales: [0.95, 1.08, 0.95],
            },
            ..AvatarPose::default()
        },
        AvatarMotionState::Working => AvatarPose {
            yaw: 0.12,
            pitch: 0.08,
            roll: 0.03,
            offset_y: -0.8,
            gaze: [0.35, -0.08],
            ribbons: vec![
                OrbitRibbon {
                    radius: 42.0,
                    tilt_x: 0.42,
                    tilt_z: -0.26,
                    start_angle: -0.7,
                    sweep_angle: 1.65,
                    thickness: 3.1,
                    opacity: 0.92,
                    color_band: 0,
                },
                OrbitRibbon {
                    radius: 45.0,
                    tilt_x: -0.34,
                    tilt_z: 0.3,
                    start_angle: 2.1,
                    sweep_angle: 1.45,
                    thickness: 2.6,
                    opacity: 0.85,
                    color_band: 1,
                },
                OrbitRibbon {
                    radius: 39.5,
                    tilt_x: 0.18,
                    tilt_z: 0.45,
                    start_angle: 0.8,
                    sweep_angle: 1.25,
                    thickness: 2.3,
                    opacity: 0.8,
                    color_band: 2,
                },
            ],
            ..AvatarPose::default()
        },
        AvatarMotionState::Waiting => AvatarPose {
            yaw: -0.18,
            pitch: 0.05,
            roll: -0.08,
            gaze: [0.58, -0.12],
            eyes: EyeLook {
                slit: 0.72,
                ..EyeLook::default()
            },
            ..AvatarPose::default()
        },
        AvatarMotionState::Blocked => AvatarPose {
            body_presence: 0.0,
            mark: StateMarkPose::Exclamation {
                opacity: 1.0,
                hop_y: -1.2,
                shake_x: 0.0,
                roll: 0.0,
                scale: 1.0,
            },
            ..AvatarPose::default()
        },
        AvatarMotionState::Paused => AvatarPose {
            yaw: 0.0,
            pitch: 0.07,
            roll: 0.0,
            offset_y: 1.4,
            eyes: EyeLook {
                closed: 1.0,
                ..EyeLook::default()
            },
            ..AvatarPose::default()
        },
        AvatarMotionState::Done => AvatarPose {
            yaw: 0.14,
            pitch: -0.08,
            roll: 0.04,
            offset_y: -1.8,
            eyes: EyeLook {
                arc: 1.0,
                ..EyeLook::default()
            },
            ribbons: build_celebration_cage(0.35, 0.88),
            ..AvatarPose::default()
        },
    };

    if !matches!(
        state,
        AvatarMotionState::Blocked | AvatarMotionState::Thinking | AvatarMotionState::Paused
    ) {
        match mood {
            AvatarMood::Neutral => {}
            AvatarMood::Happy => {
                pose.eyes.arc = 1.0;
                pose.eyes.slit = 0.0;
            }
            AvatarMood::Eager => {
                pose.offset_y = -2.4;
                pose.pitch = -0.08;
                pose.eyes.perk = 1.0;
                pose.eyes.slit = 0.0;
            }
            AvatarMood::Cheering => {
                pose.offset_y = -4.2;
                pose.pitch = -0.10;
                pose.roll = 0.07;
                pose.eyes.arc = 1.0;
                pose.eyes.slit = 0.0;
                if pose.ribbons.is_empty() {
                    pose.ribbons = build_cheer_ribbons(0.45, 0.88);
                }
            }
        }
    }

    if let Some(target) = gaze_override
        && pose.body_presence > 0.4
    {
        let gx = target.x.clamp(-1.0, 1.0);
        let gy = target.y.clamp(-1.0, 1.0);
        pose.gaze = [gx, gy];
        pose.yaw = gx * 0.24;
        pose.pitch = gy * 0.14;
    }

    pose
}

fn compute_idle_pose(t: f32, phase: f32, seed: u32) -> AvatarPose {
    // Gentle rhythmic breathing + subtle sway
    let breath = (t * 1.65 + phase).sin();
    let sway = (t * 0.78 + phase * 1.3).sin();
    let nod = (t * 0.52 + phase * 0.7).cos();

    // Smooth deterministic gaze saccades every ~2.6s
    let saccade_slot = (t / 2.6).floor() as u32;
    let saccade_u = (t / 2.6).fract();
    let prev_gx = (hash_noise(seed ^ 0x1111, saccade_slot) * 2.0 - 1.0) * 0.55;
    let next_gx = (hash_noise(seed ^ 0x1111, saccade_slot + 1) * 2.0 - 1.0) * 0.55;
    let prev_gy = (hash_noise(seed ^ 0x2222, saccade_slot) * 2.0 - 1.0) * 0.35;
    let next_gy = (hash_noise(seed ^ 0x2222, saccade_slot + 1) * 2.0 - 1.0) * 0.35;
    let ease = smoothstep(0.0, 0.22, saccade_u);
    let gx = lerp(prev_gx, next_gx, ease);
    let gy = lerp(prev_gy, next_gy, ease);

    AvatarPose {
        yaw: sway * 0.16 + gx * 0.12,
        pitch: nod * 0.06 + gy * 0.06,
        roll: sway * 0.045,
        offset_x: sway * 0.7,
        offset_y: breath * 1.45,
        scale_x: 1.0 - breath * 0.014,
        scale_y: 1.0 + breath * 0.018,
        body_presence: 1.0,
        gaze: [gx, gy],
        eyes: EyeLook {
            blink: compute_blink(t, seed),
            ..EyeLook::default()
        },
        ribbons: Vec::new(),
        mark: StateMarkPose::None,
    }
}

fn compute_thinking_pose(t: f32) -> AvatarPose {
    let cycle = 1.35_f32;
    let mut hop_y = [0.0_f32; 3];
    let mut scales = [1.0_f32; 3];
    for i in 0..3 {
        let local = ((t - i as f32 * 0.18).rem_euclid(cycle)) / cycle;
        let jump = if local < 0.45 {
            (local / 0.45 * PI).sin()
        } else {
            0.0
        };
        hop_y[i] = -jump * 9.0;
        scales[i] = 0.92 + jump * 0.22;
    }

    AvatarPose {
        body_presence: 0.0,
        mark: StateMarkPose::Dots {
            opacity: 1.0,
            hop_y,
            scales,
        },
        ..AvatarPose::default()
    }
}

fn compute_working_pose(t: f32, phase: f32, seed: u32) -> AvatarPose {
    // Focused forward pitch, lively bob, energetic darting eyes, and periodic ribbon sweeps
    let bob = (t * 4.4 + phase).sin();
    let sweep_cycle = 3.2_f32;
    let sweep_u = (t / sweep_cycle).fract();
    // Smooth fade-in and fade-out envelope so ribbons sweep cleanly around the body
    let ribbon_env = smoothstep(0.02, 0.18, sweep_u) * (1.0 - smoothstep(0.76, 0.96, sweep_u));
    let lead_angle = t * 3.1 + phase;

    // Eyes track the sweeping ribbon arc when active, or dart across work otherwise
    let dart_slot = (t / 0.85).floor() as u32;
    let dart_x = (hash_noise(seed ^ 0x3A3A, dart_slot) * 2.0 - 1.0) * 0.72;
    let dart_y = (hash_noise(seed ^ 0x4B4B, dart_slot) * 2.0 - 1.0) * 0.35;
    let track_x = lead_angle.cos() * 0.78;
    let track_y = lead_angle.sin() * 0.28;
    let gx = lerp(dart_x, track_x, ribbon_env * 0.75);
    let gy = lerp(dart_y, track_y, ribbon_env * 0.65);

    let mut ribbons = Vec::with_capacity(4);
    if ribbon_env > 0.02 {
        let configs: [(f32, f32, f32, f32, f32, f32, u8); 4] = [
            (41.5, 0.42, -0.24, 0.0, 1.55, 3.1, 0),
            (44.5, -0.34, 0.28, 2.05, 1.40, 2.7, 1),
            (39.0, 0.22, 0.44, 4.15, 1.25, 2.4, 2),
            (46.0, -0.48, -0.18, 1.15, 1.15, 2.2, 0),
        ];
        for &(radius, tilt_x, tilt_z, angle_off, span, thickness, band) in &configs {
            ribbons.push(OrbitRibbon {
                radius,
                tilt_x,
                tilt_z,
                start_angle: lead_angle + angle_off,
                sweep_angle: span * (0.45 + 0.55 * ribbon_env),
                thickness,
                opacity: ribbon_env * 0.92,
                color_band: band,
            });
        }
    }

    AvatarPose {
        yaw: gx * 0.28 + (t * 2.1 + phase).sin() * 0.08,
        pitch: 0.11 + bob * 0.04,
        roll: (t * 2.2 + phase).cos() * 0.055,
        offset_x: gx * 1.1,
        offset_y: -bob.abs() * 2.3,
        scale_x: 1.0 + bob * 0.024,
        scale_y: 1.0 - bob * 0.024,
        body_presence: 1.0,
        gaze: [gx, gy],
        eyes: EyeLook {
            blink: compute_blink(t * 1.25, seed ^ 0x99),
            ..EyeLook::default()
        },
        ribbons,
        mark: StateMarkPose::None,
    }
}

fn compute_waiting_pose(t: f32, phase: f32, seed: u32) -> AvatarPose {
    // Sideways tilt, narrowed slit eyes glancing aside, slow periodic sigh
    let sigh_cycle = 4.6_f32;
    let sigh_u = ((t + phase * 0.5) / sigh_cycle).fract();
    let sigh = if sigh_u < 0.32 {
        (sigh_u / 0.32 * PI).sin()
    } else {
        0.0
    };
    let drift = (t * 0.65 + phase).sin();

    AvatarPose {
        yaw: -0.22 + drift * 0.06,
        pitch: 0.05 + sigh * 0.07,
        roll: -0.10 + drift * 0.03,
        offset_x: -0.8,
        offset_y: 0.6 + sigh * 2.1,
        scale_x: 1.0 + sigh * 0.03,
        scale_y: 1.0 - sigh * 0.035,
        body_presence: 1.0,
        gaze: [0.62 + drift * 0.14, -0.12 + sigh * 0.18],
        eyes: EyeLook {
            blink: compute_blink(t * 0.75, seed ^ 0x44),
            slit: 0.72 + sigh * 0.18,
            ..EyeLook::default()
        },
        ribbons: Vec::new(),
        mark: StateMarkPose::None,
    }
}

fn compute_blocked_pose(t: f32) -> AvatarPose {
    // Urgent attention cue: hopping + crisp lateral rattle exclamation mark
    let cycle = 1.45_f32;
    let u = (t / cycle).fract();
    let hop = if u < 0.42 { (u / 0.42 * PI).sin() } else { 0.0 };
    let shake_env = if (0.14..0.52).contains(&u) {
        ((u - 0.14) / 0.38 * PI).sin()
    } else {
        0.0
    };
    let shake_x = (t * 36.0).sin() * 2.6 * shake_env;
    let roll = (t * 36.0).cos() * 0.11 * shake_env;

    AvatarPose {
        body_presence: 0.0,
        mark: StateMarkPose::Exclamation {
            opacity: 1.0,
            hop_y: -hop * 6.8,
            shake_x,
            roll,
            scale: 1.0 + hop * 0.08,
        },
        ..AvatarPose::default()
    }
}

fn compute_paused_pose(t: f32, phase: f32) -> AvatarPose {
    // Serene slow breathing, closed peaceful eyes, minimal movement
    let calm = (t * 0.85 + phase).sin();
    AvatarPose {
        yaw: 0.0,
        pitch: 0.07 + calm * 0.015,
        roll: 0.0,
        offset_x: 0.0,
        offset_y: 1.4 + calm * 0.55,
        scale_x: 1.0 - calm * 0.008,
        scale_y: 1.0 + calm * 0.01,
        body_presence: 1.0,
        gaze: [0.0, 0.1],
        eyes: EyeLook {
            closed: 1.0,
            ..EyeLook::default()
        },
        ribbons: Vec::new(),
        mark: StateMarkPose::None,
    }
}

fn compute_done_pose(t: f32, phase: f32) -> AvatarPose {
    // Celebratory cycle: energetic 360-degree spin inside a 3-hoop (9-ribbon) cage,
    // followed by a joyful bounce & brief rest before repeating.
    let cycle = 3.8_f32;
    let u = ((t + phase * 0.2) / cycle).fract();

    let (yaw, hop, cage_env, spin_angle) = if u < 0.46 {
        let s = smoothstep(0.0, 0.46, u);
        let bounce = (s * PI).sin();
        (s * TAU, bounce * 5.8, smoothstep(0.0, 0.12, u), t * 3.8)
    } else if u < 0.72 {
        let local = (u - 0.46) / 0.26;
        let bounce = (local * PI).sin();
        let fade = 1.0 - smoothstep(0.55, 0.72, u);
        (0.14 * (local * TAU).sin(), bounce * 3.2, fade, t * 2.6)
    } else {
        let sway = ((u - 0.72) / 0.28 * TAU).sin();
        (sway * 0.12, 0.0, 0.0, t * 1.5)
    };

    let ribbons = if cage_env > 0.02 {
        build_celebration_cage(spin_angle, cage_env)
    } else {
        Vec::new()
    };

    AvatarPose {
        yaw,
        pitch: -0.08 - hop * 0.012,
        roll: (t * 2.4).sin() * 0.06 * (0.4 + 0.6 * cage_env),
        offset_x: 0.0,
        offset_y: -hop,
        scale_x: 1.0 - hop * 0.008,
        scale_y: 1.0 + hop * 0.012,
        body_presence: 1.0,
        gaze: [0.0, -0.1],
        eyes: EyeLook {
            arc: 1.0,
            ..EyeLook::default()
        },
        ribbons,
        mark: StateMarkPose::None,
    }
}

/// Builds a 3-hoop, 9-segment orbiting celebration cage around the avatar.
fn build_celebration_cage(angle: f32, opacity: f32) -> Vec<OrbitRibbon> {
    let hoops: [(f32, f32, f32, f32, u8); 3] = [
        (43.5, 0.56, -0.35, 1.0, 0),
        (45.0, -0.52, 0.42, -1.15, 1),
        (41.5, 0.12, 0.82, 0.85, 2),
    ];
    let mut ribbons = Vec::with_capacity(9);
    for &(radius, tilt_x, tilt_z, speed, band) in &hoops {
        for seg in 0..3 {
            let start = angle * speed + seg as f32 * (TAU / 3.0);
            ribbons.push(OrbitRibbon {
                radius,
                tilt_x,
                tilt_z,
                start_angle: start,
                sweep_angle: 1.12,
                thickness: 2.5,
                opacity: opacity * 0.9,
                color_band: band,
            });
        }
    }
    ribbons
}

/// Builds a lightweight, festive 3-ribbon sparkle orbit for the `Cheering` mood.
fn build_cheer_ribbons(angle: f32, opacity: f32) -> Vec<OrbitRibbon> {
    let configs: [(f32, f32, f32, f32, f32, u8); 3] = [
        (42.5, 0.52, -0.32, 0.0, 1.05, 0),
        (44.5, -0.46, 0.38, TAU / 3.0, 0.95, 1),
        (40.5, 0.24, 0.58, 2.0 * TAU / 3.0, 0.90, 2),
    ];
    let mut ribbons = Vec::with_capacity(3);
    for &(radius, tilt_x, tilt_z, offset, sweep, band) in &configs {
        ribbons.push(OrbitRibbon {
            radius,
            tilt_x,
            tilt_z,
            start_angle: angle + offset,
            sweep_angle: sweep,
            thickness: 2.7,
            opacity,
            color_band: band,
        });
    }
    ribbons
}

/// Smoothly blends two poses during a state transition (`t` in `0.0..=1.0`).
pub fn blend_poses(from: &AvatarPose, to: &AvatarPose, t: f32) -> AvatarPose {
    let u = t.clamp(0.0, 1.0);
    // Cubic ease-out for crisp yet soft transitions
    let ease = 1.0 - (1.0 - u).powi(3);

    let mut ribbons = Vec::new();
    if ease < 0.98 {
        for r in &from.ribbons {
            let mut faded = *r;
            faded.opacity *= 1.0 - ease;
            if faded.opacity > 0.02 {
                ribbons.push(faded);
            }
        }
    }
    if ease > 0.02 {
        for r in &to.ribbons {
            let mut faded = *r;
            faded.opacity *= ease;
            if faded.opacity > 0.02 {
                ribbons.push(faded);
            }
        }
    }

    let mark = match (from.mark, to.mark) {
        (
            _,
            StateMarkPose::Dots {
                opacity,
                hop_y,
                scales,
            },
        ) if ease >= 0.25 => StateMarkPose::Dots {
            opacity: opacity * smoothstep(0.25, 0.95, ease),
            hop_y,
            scales,
        },
        (
            _,
            StateMarkPose::Exclamation {
                opacity,
                hop_y,
                shake_x,
                roll,
                scale,
            },
        ) if ease >= 0.25 => StateMarkPose::Exclamation {
            opacity: opacity * smoothstep(0.25, 0.95, ease),
            hop_y,
            shake_x,
            roll,
            scale,
        },
        (
            StateMarkPose::Dots {
                opacity,
                hop_y,
                scales,
            },
            StateMarkPose::None,
        ) if ease < 0.75 => StateMarkPose::Dots {
            opacity: opacity * (1.0 - smoothstep(0.05, 0.75, ease)),
            hop_y,
            scales,
        },
        (
            StateMarkPose::Exclamation {
                opacity,
                hop_y,
                shake_x,
                roll,
                scale,
            },
            StateMarkPose::None,
        ) if ease < 0.75 => StateMarkPose::Exclamation {
            opacity: opacity * (1.0 - smoothstep(0.05, 0.75, ease)),
            hop_y,
            shake_x,
            roll,
            scale,
        },
        _ => StateMarkPose::None,
    };

    AvatarPose {
        yaw: lerp(from.yaw, to.yaw, ease),
        pitch: lerp(from.pitch, to.pitch, ease),
        roll: lerp(from.roll, to.roll, ease),
        offset_x: lerp(from.offset_x, to.offset_x, ease),
        offset_y: lerp(from.offset_y, to.offset_y, ease),
        scale_x: lerp(from.scale_x, to.scale_x, ease),
        scale_y: lerp(from.scale_y, to.scale_y, ease),
        body_presence: lerp(from.body_presence, to.body_presence, ease),
        gaze: [
            lerp(from.gaze[0], to.gaze[0], ease),
            lerp(from.gaze[1], to.gaze[1], ease),
        ],
        eyes: EyeLook {
            blink: lerp(from.eyes.blink, to.eyes.blink, ease),
            arc: lerp(from.eyes.arc, to.eyes.arc, ease),
            slit: lerp(from.eyes.slit, to.eyes.slit, ease),
            closed: lerp(from.eyes.closed, to.eyes.closed, ease),
            perk: lerp(from.eyes.perk, to.eyes.perk, ease),
        },
        ribbons,
        mark,
    }
}

/// Stateful animator maintaining smooth cross-fades across state changes and
/// transient interactive happy bursts (e.g. when a user clicks an avatar).
#[derive(Debug, Clone)]
pub struct AvatarAnimator {
    seed: u32,
    elapsed_secs: f32,
    current_state: AvatarMotionState,
    previous_state: Option<AvatarMotionState>,
    transition_elapsed: f32,
    transition_duration: f32,
    happy_remaining: f32,
}

impl AvatarAnimator {
    pub fn new(seed: u32, initial_state: AvatarMotionState) -> Self {
        Self {
            seed,
            elapsed_secs: 0.0,
            current_state: initial_state,
            previous_state: None,
            transition_elapsed: 0.0,
            transition_duration: 0.34,
            happy_remaining: 0.0,
        }
    }

    pub fn set_state(&mut self, next: AvatarMotionState) {
        if next != self.current_state {
            self.previous_state = Some(self.current_state);
            self.current_state = next;
            self.transition_elapsed = 0.0;
        }
    }

    /// Triggers a short joyful reaction bounce (used on tap/click interaction).
    pub fn trigger_happy_burst(&mut self) {
        self.happy_remaining = 1.15;
    }

    pub fn current_state(&self) -> AvatarMotionState {
        self.current_state
    }

    pub fn is_transitioning(&self) -> bool {
        self.previous_state.is_some()
    }

    pub fn has_happy_burst(&self) -> bool {
        self.happy_remaining > 0.0
    }

    /// Advances simulation time by `dt_secs` and returns the blended pose.
    pub fn advance(
        &mut self,
        dt_secs: f32,
        gaze_override: Option<GazeTarget>,
        reduced_motion: bool,
    ) -> AvatarPose {
        let dt = dt_secs.clamp(0.0, 0.2);
        self.elapsed_secs += dt;
        if self.happy_remaining > 0.0 {
            self.happy_remaining = (self.happy_remaining - dt).max(0.0);
        }

        let mood = if self.happy_remaining > 0.0 {
            AvatarMood::Happy
        } else {
            AvatarMood::Neutral
        };

        let target_pose = compute_pose(
            self.current_state,
            self.elapsed_secs,
            self.seed,
            mood,
            gaze_override,
            reduced_motion,
        );

        if let Some(prev) = self.previous_state {
            self.transition_elapsed += dt;
            let progress = if reduced_motion || self.transition_duration <= 1e-4 {
                1.0
            } else {
                (self.transition_elapsed / self.transition_duration).clamp(0.0, 1.0)
            };
            if progress >= 1.0 {
                self.previous_state = None;
                return target_pose;
            }
            let prev_pose = compute_pose(
                prev,
                self.elapsed_secs,
                self.seed,
                mood,
                gaze_override,
                reduced_motion,
            );
            return blend_poses(&prev_pose, &target_pose, progress);
        }

        target_pose
    }
}
