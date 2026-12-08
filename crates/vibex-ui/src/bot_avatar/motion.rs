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

/// Per-Bot idle personality giving each preset silhouette its own distinct,
/// playful ambient behavior on the adoption stage and avatar carousel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BotIdlePersonality {
    #[default]
    Default,
    /// Soft pendulum rolling with occasional warm arched smiles (Orb).
    GentleRoll,
    /// Tilted playful hops with jelly squash and happy arches (Capsule).
    PillBounce,
    /// Curious cat-like head tilts with attentive watchful glances (Kitty).
    CuriousTilt,
    /// Energetic tail-wagging wiggle and joyful little hops (Puppy).
    PuppyWag,
    /// Slow dreamy floating with relaxed sleepy eyes (Cloud).
    SleepyFloat,
    /// Bouncy springy hops with landing squash (Sprout).
    BouncyHop,
    /// Cheerful swaying with frequent arched smiles (Star).
    HappySway,
    /// Crisp stepped scanning tilts like a thoughtful companion robot (Cube).
    StepScan,
    /// Warm double-beat heartbeat pulse (Heart).
    Heartbeat,
    /// Weightless figure-8 drift with curious glances (Sprite).
    Figure8,
    /// Elastic jelly breathing squash-and-stretch (Drop).
    Jelly,
    /// Carefree rolling sway (Clover).
    CloverRoll,
    /// Poised gentle chin-up nod (Crown).
    CalmNod,
    /// Cozy rhythmic tilt (Mug).
    CozyRock,
    /// Cool, poised levitation (Crystal).
    Levitate,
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
    compute_pose_with_personality(
        state,
        time_secs,
        seed,
        mood,
        gaze_override,
        BotIdlePersonality::Default,
        reduced_motion,
    )
}

/// Computes the avatar pose at `time_secs` with an explicit [`BotIdlePersonality`]
/// shaping its ambient `Idle` choreography.
pub fn compute_pose_with_personality(
    state: AvatarMotionState,
    time_secs: f32,
    seed: u32,
    mood: AvatarMood,
    gaze_override: Option<GazeTarget>,
    personality: BotIdlePersonality,
    reduced_motion: bool,
) -> AvatarPose {
    if reduced_motion {
        return compute_static_pose(state, mood, gaze_override);
    }

    let phase = hash_noise(seed, 0) * TAU;
    let t = time_secs.max(0.0);

    let mut pose = match state {
        AvatarMotionState::Idle => compute_idle_pose_for_personality(personality, t, phase, seed),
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

fn periodic_window(t: f32, phase: f32, period: f32, duty: f32) -> f32 {
    let u = ((t + phase) / period).rem_euclid(1.0);
    if u < duty { (u / duty * PI).sin() } else { 0.0 }
}

fn compute_idle_pose_for_personality(
    personality: BotIdlePersonality,
    t: f32,
    phase: f32,
    seed: u32,
) -> AvatarPose {
    let mut pose = compute_idle_pose(t, phase, seed);
    match personality {
        BotIdlePersonality::Default => pose,
        BotIdlePersonality::GentleRoll => {
            // Orb: warm pendulum rolling + cozy bounce + occasional gentle smile
            let roll_wave = (t * 1.15 + phase).sin();
            let bob = (t * 2.1 + phase).cos();
            let smile = periodic_window(t, phase * 1.7, 6.2, 0.28);
            pose.roll = roll_wave * 0.14;
            pose.yaw = roll_wave * 0.22 + pose.gaze[0] * 0.12;
            pose.offset_x = roll_wave * 1.4;
            pose.offset_y = bob * 1.9 - smile * 1.2;
            pose.scale_x = 1.0 - bob * 0.018;
            pose.scale_y = 1.0 + bob * 0.022;
            pose.eyes.arc = pose.eyes.arc.max(smile * 0.92);
            if smile > 0.25 {
                pose.eyes.blink *= 0.2;
            }
            pose
        }
        BotIdlePersonality::PillBounce => {
            // Capsule: jaunty diagonal tilt (-10° base) + buoyant jelly hops + happy arches
            let hop_cycle = ((t * 0.92 + phase * 0.4) % 1.0 + 1.0) % 1.0;
            let hop = if hop_cycle < 0.42 {
                (hop_cycle / 0.42 * PI).sin()
            } else {
                0.0
            };
            let land = if (0.42..0.60).contains(&hop_cycle) {
                ((hop_cycle - 0.42) / 0.18 * PI).sin()
            } else {
                0.0
            };
            let smile = periodic_window(t, phase * 0.9, 5.4, 0.30);
            pose.roll = -0.17 + (t * 1.65 + phase).sin() * 0.085 + hop * 0.06;
            pose.yaw = (t * 1.1 + phase).sin() * 0.18 + pose.gaze[0] * 0.12;
            pose.offset_y = -hop * 4.2 + land * 1.1;
            pose.scale_x = 1.0 - hop * 0.045 + land * 0.055;
            pose.scale_y = 1.0 + hop * 0.065 - land * 0.055;
            pose.eyes.arc = pose.eyes.arc.max(smile * 0.9);
            if smile > 0.25 {
                pose.eyes.blink *= 0.2;
            }
            pose
        }
        BotIdlePersonality::CuriousTilt => {
            // Kitty: curious cat-like head tilts with attentive watchful pauses
            let tilt_slot = (t / 2.9).floor() as u32;
            let tilt_u = (t / 2.9).fract();
            let prev_tilt = (hash_noise(seed ^ 0x621A, tilt_slot) * 2.0 - 1.0) * 0.16;
            let next_tilt = (hash_noise(seed ^ 0x621A, tilt_slot + 1) * 2.0 - 1.0) * 0.16;
            let tilt = lerp(prev_tilt, next_tilt, smoothstep(0.0, 0.28, tilt_u));
            let purr = (t * 2.1 + phase).sin();
            pose.roll = tilt + purr * 0.025;
            pose.yaw = tilt * 1.2 + pose.gaze[0] * 0.14;
            pose.pitch = -0.03 + (t * 1.2 + phase).sin() * 0.045;
            pose.offset_y = purr * 1.35;
            pose.scale_x = 1.0 - purr * 0.015;
            pose.scale_y = 1.0 + purr * 0.018;
            pose
        }
        BotIdlePersonality::PuppyWag => {
            // Puppy: cheerful energetic wagging wiggle + excited little bounces + happy arches
            let wag = (t * 5.2 + phase).sin();
            let hop_env = periodic_window(t, phase * 1.1, 3.4, 0.45);
            let bounce = (t * 4.2 + phase).sin().abs() * hop_env;
            pose.yaw = wag * 0.16 + pose.gaze[0] * 0.12;
            pose.roll = wag * 0.095;
            pose.offset_x = wag * 0.9;
            pose.offset_y = -bounce * 3.8 + (t * 2.0 + phase).sin() * 0.8;
            pose.scale_x = 1.0 - bounce * 0.035;
            pose.scale_y = 1.0 + bounce * 0.048;
            pose.eyes.arc = pose.eyes.arc.max(hop_env * 0.88);
            if hop_env > 0.3 {
                pose.eyes.blink *= 0.2;
            }
            pose
        }
        BotIdlePersonality::SleepyFloat => {
            // Cloud: slow dreamy drift + gentle drowsiness
            let drift = (t * 0.72 + phase).sin();
            let drowsy = 0.5 + 0.5 * (t * 0.48 + phase * 1.4).sin();
            pose.yaw = drift * 0.11;
            pose.pitch = 0.05 + drowsy * 0.04;
            pose.roll = (t * 0.55 + phase).cos() * 0.055;
            pose.offset_x = drift * 1.3;
            pose.offset_y = (t * 0.95 + phase).sin() * 2.8;
            pose.scale_x = 1.0 + (t * 0.95 + phase).cos() * 0.02;
            pose.scale_y = 1.0 - (t * 0.95 + phase).cos() * 0.02;
            pose.eyes.slit = pose.eyes.slit.max(0.35 + drowsy * 0.38);
            pose
        }
        BotIdlePersonality::BouncyHop => {
            // Sprout: lively spring hops with playful landing squash
            let cycle = ((t * 0.78 + phase * 0.3) % 1.0 + 1.0) % 1.0;
            let hop = if cycle < 0.38 {
                (cycle / 0.38 * PI).sin()
            } else {
                0.0
            };
            let squash = if (0.38..0.56).contains(&cycle) {
                ((cycle - 0.38) / 0.18 * PI).sin()
            } else {
                0.0
            };
            pose.offset_y = -hop * 5.2 + squash * 1.3;
            pose.scale_x = 1.0 - hop * 0.055 + squash * 0.075;
            pose.scale_y = 1.0 + hop * 0.08 - squash * 0.07;
            pose.roll = (t * 1.9 + phase).sin() * 0.075;
            pose.eyes.perk = pose.eyes.perk.max(hop * 0.65);
            pose
        }
        BotIdlePersonality::HappySway => {
            // Star: sunny rhythmic sway with frequent warm arched smiles
            let sway = (t * 1.55 + phase).sin();
            let smile = periodic_window(t, phase * 0.8, 4.4, 0.46);
            pose.yaw = sway * 0.22;
            pose.roll = sway * 0.11;
            pose.offset_x = sway * 1.1;
            pose.offset_y = -(t * 3.1 + phase).sin().abs() * 2.1;
            pose.eyes.arc = pose.eyes.arc.max(smile * 0.96);
            if smile > 0.25 {
                pose.eyes.blink *= 0.15;
            }
            pose
        }
        BotIdlePersonality::StepScan => {
            // Cube: crisp quantized robotic head turns + focused pauses
            let slot = (t / 1.9).floor() as u32;
            let u = (t / 1.9).fract();
            let step_e = smoothstep(0.0, 0.16, u);
            let prev_a = (hash_noise(seed ^ 0x7171, slot) * 2.0 - 1.0) * 0.32;
            let next_a = (hash_noise(seed ^ 0x7171, slot + 1) * 2.0 - 1.0) * 0.32;
            let yaw = lerp(prev_a, next_a, step_e);
            pose.yaw = yaw;
            pose.pitch = (t * 0.9 + phase).sin() * 0.04;
            pose.roll = yaw * 0.12;
            pose.offset_x = 0.0;
            pose.offset_y = (t * 1.8 + phase).sin() * 0.9;
            pose.gaze = [(yaw * 1.9).clamp(-0.85, 0.85), pose.gaze[1] * 0.5];
            pose
        }
        BotIdlePersonality::Heartbeat => {
            // Heart: warm double-beat lub-dub pulse
            let u = ((t * 0.85 + phase * 0.25) % 1.0 + 1.0) % 1.0;
            let beat1 = if u < 0.16 { (u / 0.16 * PI).sin() } else { 0.0 };
            let beat2 = if (0.20..0.34).contains(&u) {
                ((u - 0.20) / 0.14 * PI).sin() * 0.72
            } else {
                0.0
            };
            let pulse = beat1.max(beat2);
            pose.scale_x = 1.0 + pulse * 0.068;
            pose.scale_y = 1.0 + pulse * 0.068;
            pose.offset_y = (t * 1.4 + phase).sin() * 1.5 - pulse * 1.4;
            pose.roll = (t * 1.0 + phase).sin() * 0.06;
            pose.eyes.arc = pose.eyes.arc.max(beat2 * 0.85);
            pose
        }
        BotIdlePersonality::Figure8 => {
            // Sprite: airy figure-8 Lissajous hover
            let s1 = (t * 1.05 + phase).sin();
            let s2 = (t * 2.1 + phase * 2.0).sin();
            pose.offset_x = s1 * 2.6;
            pose.offset_y = s2 * 2.4;
            pose.yaw = s1 * 0.24;
            pose.roll = -s1 * 0.095;
            pose.pitch = s2 * 0.06;
            pose
        }
        BotIdlePersonality::Jelly => {
            // Drop: elastic jelly breathing squash & stretch
            let wave = (t * 2.25 + phase).sin();
            pose.scale_x = 1.0 - wave * 0.055;
            pose.scale_y = 1.0 + wave * 0.065;
            pose.offset_y = -wave * 1.9;
            pose.roll = (t * 1.15 + phase).cos() * 0.06;
            pose
        }
        BotIdlePersonality::CloverRoll => {
            // Clover: lighthearted rolling sway
            let sway = (t * 1.35 + phase).sin();
            pose.roll = sway * 0.13;
            pose.yaw = sway * 0.17;
            pose.offset_x = sway * 1.1;
            pose.offset_y = (t * 2.7 + phase).cos() * 1.4;
            pose
        }
        BotIdlePersonality::CalmNod => {
            // Crown: composed chin-up nod with regal steadiness
            let nod = (t * 1.05 + phase).sin();
            pose.yaw = (t * 0.62 + phase).sin() * 0.14;
            pose.pitch = -0.05 + nod * 0.065;
            pose.roll = (t * 0.62 + phase).cos() * 0.035;
            pose.offset_y = nod * 1.3;
            pose
        }
        BotIdlePersonality::CozyRock => {
            // Mug: cozy gentle rocking tilt
            let rock = (t * 1.25 + phase).sin();
            pose.roll = rock * 0.095;
            pose.yaw = rock * 0.12;
            pose.offset_y = (t * 2.5 + phase).cos() * 1.05;
            pose.scale_x = 1.0 + (t * 1.25 + phase).cos() * 0.014;
            pose.scale_y = 1.0 - (t * 1.25 + phase).cos() * 0.014;
            pose
        }
        BotIdlePersonality::Levitate => {
            // Crystal: serene slow levitation with subtle 3D facet turn
            let float_y = (t * 1.1 + phase).sin();
            let turn = (t * 0.65 + phase).sin();
            pose.offset_y = float_y * 3.1;
            pose.yaw = turn * 0.30;
            pose.pitch = -0.04 + (t * 0.85 + phase).cos() * 0.045;
            pose.roll = turn * 0.04;
            pose
        }
    }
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
