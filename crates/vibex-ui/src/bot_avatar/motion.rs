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
    /// `0.0` = normal, `1.0..=1.35` = bright widened curious/expectant sparkle.
    pub perk: f32,
    /// Single-eye playful wink (`-1.0` = left eye winks, `+1.0` = right eye winks).
    pub wink: f32,
    /// `0.0` = neutral, `1.0` = laughing squeezed chevrons (`> <`).
    pub laugh: f32,
    /// `0.0` = neutral, `1.0` = bright four-point starry eyes (`✦ ✦`).
    pub star: f32,
    /// `0.0` = neutral, `1.0` = warm plump heart eyes (`♥ ♥`).
    pub heart: f32,
    /// Top eyelid slant: `+1.0` = focused/determined (`\ /`), `-1.0` = shy/puppy (`/ \`).
    pub brow: f32,
    /// `0.0` = open, `1.0` = flat lowered upper eyelid (suspicious side-eye / drowsy).
    pub upper_lid: f32,
    /// `0.0` = open, `1.0` = raised lower cheek smile crescent (proud / smug `◠ ◠`).
    pub lower_lid: f32,
    /// Asymmetric curious squint (`-1.0` = left wide / right squint, `+1.0` = right wide / left squint).
    pub asym: f32,
    /// `0.0` = filled eye, `1.0` = startled/dizzy hollow ring eye (`○ ○`).
    pub ring: f32,
}

impl Default for EyeLook {
    fn default() -> Self {
        Self {
            blink: 0.0,
            arc: 0.0,
            slit: 0.0,
            closed: 0.0,
            perk: 0.0,
            wink: 0.0,
            laugh: 0.0,
            star: 0.0,
            heart: 0.0,
            brow: 0.0,
            upper_lid: 0.0,
            lower_lid: 0.0,
            asym: 0.0,
            ring: 0.0,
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
                pose.eyes.upper_lid = 0.0;
                pose.eyes.brow = 0.0;
                pose.eyes.ring = 0.0;
                pose.offset_y -= 1.2 * (t * 5.2).sin().abs();
            }
            AvatarMood::Eager => {
                // Perked-up expectant bounce, bright wide eyes, curious playful head wiggle
                let pulse = (t * 6.2 + phase).sin();
                let bounce = pulse.abs();
                pose.offset_y = -2.2 - bounce * 2.6;
                pose.pitch = -0.10 + (t * 3.1 + phase).sin() * 0.035;
                pose.roll = (t * 4.6 + phase).sin() * 0.095;
                pose.yaw *= 0.45;
                pose.scale_x = 1.0 - bounce * 0.03;
                pose.scale_y = 1.03 + bounce * 0.045;
                pose.eyes = EyeLook {
                    blink: pose.eyes.blink * 0.2,
                    perk: 1.08,
                    ..EyeLook::default()
                };
            }
            AvatarMood::Cheering => {
                // Ribbon-free varied celebratory greeting selected from `seed`.
                apply_cheering_reaction(&mut pose, t, seed);
            }
        }
    }

    if let Some(target) = gaze_override
        && pose.body_presence > 0.4
    {
        let gx = target.x.clamp(-1.0, 1.0);
        let gy = target.y.clamp(-1.0, 1.0);
        pose.gaze[0] = lerp(pose.gaze[0], gx, 0.90);
        pose.gaze[1] = lerp(pose.gaze[1], gy, 0.90);
        // Preserve full-turn spins instead of snapping yaw back mid-twirl.
        if pose.yaw.abs() < 1.15 {
            pose.yaw = lerp(pose.yaw, gx * 0.30, 0.74);
        }
        pose.pitch = lerp(pose.pitch, gy * 0.20, 0.74);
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

/// Expressive multi-beat micro-acts chained continuously during `Idle` so Bots
/// feel spontaneously alive (looking around, widening eyes, hopping, winking,
/// starry sparkle, heart eyes, `> <` laughing, suspicious side-eye, curious
/// asymmetric squint, shy puppy eyes, proud smug crescents, drowsy nod-wake,
/// startling, stretching, and twirling) rather than looping one sine wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleMicroAct {
    /// Crisp left-right look-around (东张西望 / 左顾右盼) with head follow-through.
    LookAround,
    /// Eyes enlarge noticeably with curious head tilt & lean-in (眼睛放大 + 歪头看).
    WideEyedZoom,
    /// Anticipation crouch + joyful double hop with elastic squash & stretch (上下连跳).
    DoubleHop,
    /// Looks high up overhead then peeks down curiously (抬头望天 + 低头打量).
    PeekUpDown,
    /// Happy arched eyes with playful rhythmic shimmy & mini-bounces (弯眼摇摆).
    HappyWiggle,
    /// Cheeky single-eye wink with bright widened opposite eye & head tilt (俏皮眨眼).
    PlayfulWink,
    /// Tiny surprised jolt with hollow startled eyes followed by rapid left/right check (小惊讶).
    StartleDoubleTake,
    /// Elastic vertical stretch followed by soft jelly squish settle (Q弹伸懒腰).
    SquishStretch,
    /// Airy playful 360° twirl with a happy landing bounce (转个小圈回眸).
    SpinTwirl,
    /// Relaxed breathing beat with gentle curious glance for natural pacing contrast.
    CalmScan,
    /// Asymmetric one-big one-squint curious stare with head tilt (疑惑大小眼 `O o`).
    CuriousSquint,
    /// Lowered flat upper eyelids with slow sideways suspicious peer (半眯斜眼“盯——”).
    SuspiciousPeer,
    /// Sudden eureka bounce with four-point starry eyes (灵光一闪星星眼 `✦ ✦`).
    StarrySparkle,
    /// Squeezed `> <` laughing chevrons with giggly rapid mini-hops (爆笑挤眼 `> <`).
    LaughSquint,
    /// Soft drooping outer brows with gentle bashful rock (害羞软萌八字眼 `/ \`).
    ShyPuppy,
    /// Raised lower cheek smile crescents with poised chin-up pride (得意半月笑 `◠ ◠`).
    ProudSmug,
    /// Sleepy heavy eyelids nodding down then jolting wide awake (打瞌睡惊醒).
    DrowsyYawn,
    /// Warm plump heart eyes with floating affectionate sway (满眼小爱心 `♥ ♥`).
    HeartAdmire,
}

fn personality_repertoire(personality: BotIdlePersonality) -> &'static [IdleMicroAct] {
    use IdleMicroAct::*;
    match personality {
        BotIdlePersonality::Default => &[
            LookAround,
            WideEyedZoom,
            DoubleHop,
            CuriousSquint,
            StarrySparkle,
            PlayfulWink,
            LaughSquint,
            SuspiciousPeer,
            ShyPuppy,
            ProudSmug,
            HeartAdmire,
            DrowsyYawn,
            PeekUpDown,
            HappyWiggle,
            StartleDoubleTake,
            SquishStretch,
            SpinTwirl,
            CalmScan,
        ],
        BotIdlePersonality::GentleRoll => &[
            LookAround,
            HappyWiggle,
            WideEyedZoom,
            HeartAdmire,
            PlayfulWink,
            ShyPuppy,
            ProudSmug,
            DoubleHop,
            SquishStretch,
            CalmScan,
        ],
        BotIdlePersonality::PillBounce => &[
            DoubleHop,
            LaughSquint,
            SquishStretch,
            StarrySparkle,
            LookAround,
            PlayfulWink,
            WideEyedZoom,
            SpinTwirl,
            CuriousSquint,
        ],
        BotIdlePersonality::CuriousTilt => &[
            CuriousSquint,
            WideEyedZoom,
            LookAround,
            SuspiciousPeer,
            ProudSmug,
            PeekUpDown,
            StartleDoubleTake,
            PlayfulWink,
            StarrySparkle,
        ],
        BotIdlePersonality::PuppyWag => &[
            DoubleHop,
            HeartAdmire,
            LaughSquint,
            ShyPuppy,
            HappyWiggle,
            LookAround,
            WideEyedZoom,
            SpinTwirl,
            StarrySparkle,
        ],
        BotIdlePersonality::SleepyFloat => &[
            DrowsyYawn,
            CalmScan,
            ShyPuppy,
            SquishStretch,
            PeekUpDown,
            ProudSmug,
            LookAround,
            HappyWiggle,
        ],
        BotIdlePersonality::BouncyHop => &[
            DoubleHop,
            StarrySparkle,
            LaughSquint,
            SquishStretch,
            WideEyedZoom,
            LookAround,
            SpinTwirl,
            CuriousSquint,
        ],
        BotIdlePersonality::HappySway => &[
            StarrySparkle,
            LaughSquint,
            HappyWiggle,
            PlayfulWink,
            ProudSmug,
            HeartAdmire,
            DoubleHop,
            SpinTwirl,
        ],
        BotIdlePersonality::StepScan => &[
            SuspiciousPeer,
            CuriousSquint,
            LookAround,
            PeekUpDown,
            StartleDoubleTake,
            WideEyedZoom,
            ProudSmug,
            CalmScan,
        ],
        BotIdlePersonality::Heartbeat => &[
            HeartAdmire,
            ShyPuppy,
            StarrySparkle,
            HappyWiggle,
            PlayfulWink,
            WideEyedZoom,
            LaughSquint,
            LookAround,
        ],
        BotIdlePersonality::Figure8 => &[
            PeekUpDown,
            CuriousSquint,
            SpinTwirl,
            SuspiciousPeer,
            LookAround,
            StartleDoubleTake,
            PlayfulWink,
            StarrySparkle,
        ],
        BotIdlePersonality::Jelly => &[
            SquishStretch,
            DoubleHop,
            ShyPuppy,
            LaughSquint,
            WideEyedZoom,
            DrowsyYawn,
            LookAround,
            HeartAdmire,
        ],
        BotIdlePersonality::CloverRoll => &[
            LaughSquint,
            HappyWiggle,
            PlayfulWink,
            StarrySparkle,
            LookAround,
            DoubleHop,
            ProudSmug,
            SpinTwirl,
        ],
        BotIdlePersonality::CalmNod => &[
            ProudSmug,
            SuspiciousPeer,
            LookAround,
            CuriousSquint,
            StarrySparkle,
            CalmScan,
            PlayfulWink,
            PeekUpDown,
        ],
        BotIdlePersonality::CozyRock => &[
            DrowsyYawn,
            ProudSmug,
            ShyPuppy,
            SquishStretch,
            HappyWiggle,
            HeartAdmire,
            LookAround,
            CalmScan,
        ],
        BotIdlePersonality::Levitate => &[
            CuriousSquint,
            SuspiciousPeer,
            StarrySparkle,
            SpinTwirl,
            PeekUpDown,
            ProudSmug,
            WideEyedZoom,
            LookAround,
        ],
    }
}

fn pick_micro_act(personality: BotIdlePersonality, seed: u32, slot: u32) -> IdleMicroAct {
    let list = personality_repertoire(personality);
    let n = list.len();
    let idx = ((hash_noise(seed ^ 0x4E6D, slot) * n as f32).floor() as usize).min(n - 1);
    if slot == 0 || n <= 1 {
        return list[idx];
    }
    let prev_idx = ((hash_noise(seed ^ 0x4E6D, slot - 1) * n as f32).floor() as usize).min(n - 1);
    if idx == prev_idx {
        list[(idx + 1) % n]
    } else {
        list[idx]
    }
}

/// Smooth trapezoid window that is `0.0` at `a` and `d`, `1.0` across `[b, c]`.
#[inline]
fn band(u: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    smoothstep(a, b, u) * (1.0 - smoothstep(c, d, u))
}

/// Single clean sine hump over `[a, b]` (`0.0` outside).
#[inline]
fn hump(u: f32, a: f32, b: f32) -> f32 {
    if u <= a || u >= b || b <= a {
        0.0
    } else {
        ((u - a) / (b - a) * PI).sin()
    }
}

/// Layers a continuous, seed-staggered sequence of expressive multi-beat
/// micro-acts seamlessly over the Bot's baseline idle pose.
fn apply_idle_micro_act(pose: &mut AvatarPose, personality: BotIdlePersonality, t: f32, seed: u32) {
    // Slightly varied per-Bot tempo (2.75s..3.45s) and staggered timeline start so
    // companions in a row never move in lockstep.
    let act_dur = 2.75 + hash_noise(seed ^ 0x91A2, 3) * 0.70;
    let time_shift = hash_noise(seed ^ 0x33C7, 5) * 29.0;
    let shifted = (t + time_shift).max(0.0);
    let slot = (shifted / act_dur).floor() as u32;
    let u = (shifted / act_dur).fract();

    let act = pick_micro_act(personality, seed, slot);
    let dir = if hash_noise(seed ^ 0xBEEF, slot) > 0.5 {
        1.0_f32
    } else {
        -1.0_f32
    };

    // SleepyFloat keeps gestures slightly gentler and dreamier.
    let energy = match personality {
        BotIdlePersonality::SleepyFloat => 0.72,
        BotIdlePersonality::CalmNod | BotIdlePersonality::CozyRock => 0.86,
        BotIdlePersonality::PuppyWag
        | BotIdlePersonality::BouncyHop
        | BotIdlePersonality::PillBounce => 1.12,
        _ => 1.0,
    };

    // Global zero-at-boundary envelope guaranteeing zero pops across slot boundaries.
    let env = band(u, 0.0, 0.11, 0.89, 1.0);

    match act {
        IdleMicroAct::LookAround => {
            // Crisp 3-beat east-west look-around: eyes lead, head follows with curious tilt.
            let look_a = band(u, 0.04, 0.16, 0.34, 0.46);
            let look_b = band(u, 0.44, 0.56, 0.75, 0.89);
            let head_a = band(u, 0.08, 0.22, 0.35, 0.48);
            let head_b = band(u, 0.48, 0.62, 0.76, 0.91);
            let whip_hop = hump(u, 0.38, 0.54);
            let end_blink = hump(u, 0.82, 0.91);

            let gx = (look_a - look_b) * 0.96 * dir;
            let gy = (-0.22 * look_a + 0.14 * look_b) * energy;
            pose.gaze[0] = lerp(pose.gaze[0], gx, (look_a + look_b).clamp(0.0, 1.0));
            pose.gaze[1] = lerp(pose.gaze[1], gy, (look_a + look_b).clamp(0.0, 1.0));
            pose.yaw += (head_a - head_b) * 0.34 * dir * energy;
            pose.roll += (head_a - head_b) * 0.11 * dir * energy;
            pose.pitch += (-0.06 * head_a + 0.04 * head_b) * energy;
            pose.offset_x += (head_a - head_b) * 2.1 * dir * energy;
            pose.offset_y -= (whip_hop * 2.4 + (head_a + head_b) * 0.9) * energy;
            pose.eyes.perk = pose.eyes.perk.max((look_a + look_b) * 0.42 * energy);
            pose.eyes.slit *= 1.0 - 0.8 * (look_a + look_b).clamp(0.0, 1.0);
            pose.eyes.blink = pose.eyes.blink.max(end_blink);
        }
        IdleMicroAct::WideEyedZoom => {
            // Sudden curious wide-eyed pop + inquisitive head tilt + lean closer.
            let focus = band(u, 0.07, 0.20, 0.74, 0.90);
            let pop_overshoot = hump(u, 0.08, 0.28);
            let scan_x = ((u - 0.20) * 6.5).sin() * 0.52 * dir * focus;
            let scan_y = -0.24 * focus + ((u - 0.20) * 4.2).cos() * 0.12 * focus;
            let end_blink = hump(u, 0.79, 0.88);

            pose.gaze[0] = lerp(pose.gaze[0], scan_x, focus * 0.92);
            pose.gaze[1] = lerp(pose.gaze[1], scan_y, focus * 0.92);
            pose.roll += focus * 0.20 * dir * energy;
            pose.yaw += focus * 0.16 * dir * energy;
            pose.pitch -= focus * 0.09 * energy;
            pose.offset_y -= (focus * 2.2 + pop_overshoot * 2.1) * energy;
            // Subtle pop-closer scale lift + elastic overshoot
            let zoom = (focus * 0.065 + pop_overshoot * 0.045) * energy;
            pose.scale_x += zoom;
            pose.scale_y += zoom * 1.1;
            pose.eyes.perk = pose
                .eyes
                .perk
                .max((focus * 1.05 + pop_overshoot * 0.28).min(1.35));
            pose.eyes.slit *= 1.0 - focus;
            pose.eyes.blink = if focus > 0.35 && end_blink < 0.1 {
                pose.eyes.blink * 0.15
            } else {
                pose.eyes.blink.max(end_blink)
            };
        }
        IdleMicroAct::DoubleHop => {
            // Anticipation crouch -> big wide-eyed hop -> squash -> happy second hop!
            let crouch = hump(u, 0.02, 0.19);
            let hop1 = hump(u, 0.18, 0.50);
            let land1 = hump(u, 0.48, 0.62);
            let hop2 = hump(u, 0.60, 0.86);
            let land2 = hump(u, 0.84, 0.96);

            let squash = (crouch * 0.85 + land1 * 1.0 + land2 * 0.55) * energy;
            let lift = (hop1 * 9.8 + hop2 * 6.8) * energy;
            pose.offset_y += squash * 2.5 - lift;
            pose.scale_x += squash * 0.105 - (hop1 * 0.085 + hop2 * 0.065) * energy;
            pose.scale_y += -squash * 0.11 + (hop1 * 0.125 + hop2 * 0.095) * energy;
            pose.yaw += (hop1 * 0.24 - hop2 * 0.26) * dir * energy;
            pose.roll += (hop1 * 0.11 - hop2 * 0.12) * dir * energy;
            pose.pitch += (crouch * 0.09 - hop1 * 0.11 - hop2 * 0.08) * energy;
            pose.offset_x += (hop1 * 1.4 - hop2 * 1.4) * dir * energy;

            pose.eyes.perk = pose.eyes.perk.max(hop1 * 0.95);
            pose.eyes.arc = pose.eyes.arc.max(hop2 * 0.95);
            pose.eyes.slit *= 1.0 - (hop1 + hop2).clamp(0.0, 1.0);
            if hop1 > 0.2 || hop2 > 0.2 {
                pose.eyes.blink *= 0.1;
            }
        }
        IdleMicroAct::PeekUpDown => {
            // Gaze & chin track up overhead, hold in wonder, then peek down curiously.
            let up = band(u, 0.05, 0.18, 0.39, 0.52);
            let down = band(u, 0.50, 0.62, 0.79, 0.91);

            let gx = (up * 0.34 - down * 0.28) * dir;
            let gy = -up * 0.96 + down * 0.86;
            let w = (up + down).clamp(0.0, 1.0);
            pose.gaze[0] = lerp(pose.gaze[0], gx, w * 0.92);
            pose.gaze[1] = lerp(pose.gaze[1], gy, w * 0.92);
            pose.pitch += (-up * 0.26 + down * 0.21) * energy;
            pose.yaw += (up * 0.16 - down * 0.14) * dir * energy;
            pose.roll += (up * 0.08 - down * 0.10) * dir * energy;
            pose.offset_y += (-up * 2.8 + down * 1.6) * energy;
            pose.scale_x += (-up * 0.03 + down * 0.03) * energy;
            pose.scale_y += (up * 0.055 - down * 0.035) * energy;
            pose.eyes.perk = pose.eyes.perk.max(up * 0.78 * energy);
            pose.eyes.slit *= 1.0 - up * 0.85;
        }
        IdleMicroAct::HappyWiggle => {
            // Joyful smiling eyes + rhythmic side-to-side shimmy & mini-bounces.
            let smile = band(u, 0.08, 0.20, 0.80, 0.93);
            let wiggle = (u * 3.0 * TAU).sin() * env;
            let bounce = (u * 3.0 * PI).sin().abs() * env;

            pose.yaw += wiggle * 0.24 * dir * energy;
            pose.roll += wiggle * 0.15 * dir * energy;
            pose.offset_x += wiggle * 2.2 * dir * energy;
            pose.offset_y -= bounce * 3.8 * energy;
            pose.scale_x -= bounce * 0.035 * energy;
            pose.scale_y += bounce * 0.048 * energy;
            pose.eyes.arc = pose.eyes.arc.max(smile * 0.98);
            pose.eyes.slit *= 1.0 - smile;
            if smile > 0.25 {
                pose.eyes.blink *= 0.1;
            }
        }
        IdleMicroAct::PlayfulWink => {
            // Single-eye cheeky wink + bright wide opposite eye + playful tilt & lift.
            let hold = band(u, 0.10, 0.22, 0.72, 0.88);
            let pop = hump(u, 0.12, 0.36);

            pose.roll += hold * 0.19 * dir * energy;
            pose.yaw -= hold * 0.18 * dir * energy;
            pose.pitch -= hold * 0.07 * energy;
            pose.offset_y -= (hold * 2.4 + pop * 2.0) * energy;
            pose.scale_y += pop * 0.055 * energy;
            pose.scale_x -= pop * 0.03 * energy;
            pose.gaze[0] = lerp(pose.gaze[0], -0.25 * dir, hold * 0.75);
            pose.gaze[1] = lerp(pose.gaze[1], -0.10, hold * 0.75);
            pose.eyes.wink = dir * hold;
            pose.eyes.perk = pose.eyes.perk.max(hold * 0.85);
            pose.eyes.slit *= 1.0 - hold;
            if hold > 0.2 {
                pose.eyes.blink = 0.0;
            }
        }
        IdleMicroAct::StartleDoubleTake => {
            // Crisp surprised jolt with hollow shocked ring eyes -> wide-eyed rapid check -> exhale.
            let jolt = hump(u, 0.04, 0.25);
            let check_a = band(u, 0.25, 0.34, 0.50, 0.58);
            let check_b = band(u, 0.56, 0.65, 0.78, 0.87);
            let exhale = hump(u, 0.83, 0.97);
            let shiver = (u * 26.0 * PI).sin() * jolt;

            pose.offset_y += (-jolt * 6.4 + exhale * 1.8) * energy;
            pose.offset_x += shiver * 1.9 * energy;
            pose.scale_x += (-jolt * 0.085 + exhale * 0.04) * energy;
            pose.scale_y += (jolt * 0.12 - exhale * 0.045) * energy;
            pose.yaw += (check_a * 0.38 - check_b * 0.36) * dir * energy;
            pose.roll += (shiver * 0.09 + (check_a - check_b) * 0.09 * dir) * energy;
            let gx = (check_a - check_b) * 0.98 * dir;
            let w = (check_a + check_b).clamp(0.0, 1.0);
            pose.gaze[0] = lerp(pose.gaze[0], gx, w);
            pose.gaze[1] = lerp(pose.gaze[1], -0.18 * jolt, jolt.max(w * 0.4));
            pose.eyes.ring = pose.eyes.ring.max(band(u, 0.05, 0.11, 0.20, 0.27));
            pose.eyes.perk = pose
                .eyes
                .perk
                .max((jolt * 1.25 + check_a * 0.92 + check_b * 0.70).min(1.35));
            pose.eyes.slit *= 1.0 - (jolt + w).clamp(0.0, 1.0);
            if jolt > 0.12 || w > 0.2 {
                pose.eyes.blink *= 0.1;
            } else {
                pose.eyes.blink = pose.eyes.blink.max(exhale * 0.85);
            }
        }
        IdleMicroAct::SquishStretch => {
            // Elastic vertical morning stretch -> soft jelly squish -> crisp bounce-back.
            let stretch = hump(u, 0.06, 0.48);
            let squish = hump(u, 0.46, 0.84);
            let settle_blink = hump(u, 0.78, 0.88);

            pose.offset_y += (-stretch * 4.8 + squish * 2.8) * energy;
            pose.scale_y += (stretch * 0.15 - squish * 0.125) * energy;
            pose.scale_x += (-stretch * 0.105 + squish * 0.13) * energy;
            pose.pitch += (-stretch * 0.11 + squish * 0.07) * energy;
            pose.roll += (stretch * 0.07 - squish * 0.09) * dir * energy;
            pose.eyes.arc = pose.eyes.arc.max(stretch * 0.88);
            pose.eyes.blink = pose.eyes.blink.max(settle_blink);
        }
        IdleMicroAct::SpinTwirl => {
            // Joyful airy 360-degree twirl with wide-eyed takeoff and smiling landing!
            let spin_u = smoothstep(0.08, 0.74, u);
            let spin_lift = hump(u, 0.08, 0.74);
            let land_bounce = hump(u, 0.74, 0.93);

            pose.yaw += spin_u * TAU * dir;
            pose.offset_y -= (spin_lift * 7.6 + land_bounce * 2.6) * energy;
            pose.roll += spin_lift * 0.13 * dir * energy;
            pose.pitch -= spin_lift * 0.09 * energy;
            pose.scale_x += (-spin_lift * 0.055 + land_bounce * 0.05) * energy;
            pose.scale_y += (spin_lift * 0.085 - land_bounce * 0.04) * energy;
            pose.eyes.perk = pose.eyes.perk.max(hump(u, 0.06, 0.36) * 0.85);
            pose.eyes.arc = pose.eyes.arc.max(band(u, 0.58, 0.70, 0.86, 0.96) * 0.98);
            pose.eyes.slit *= 1.0 - (spin_lift + land_bounce).clamp(0.0, 1.0);
            if spin_lift > 0.15 {
                pose.eyes.blink = 0.0;
            }
        }
        IdleMicroAct::CalmScan => {
            // Relaxed contrast beat: gentle curious side glance + soft nod + easy breath.
            let glance = band(u, 0.16, 0.34, 0.66, 0.86);
            pose.gaze[0] = lerp(pose.gaze[0], 0.58 * dir, glance * 0.8);
            pose.gaze[1] = lerp(pose.gaze[1], -0.14, glance * 0.7);
            pose.yaw += glance * 0.14 * dir * energy;
            pose.roll += glance * 0.05 * dir * energy;
            pose.offset_y -= glance * 0.9 * energy;
        }
        IdleMicroAct::CuriousSquint => {
            // Asymmetric big-eye / squinted-eye inquisitive look ("hmm? what's that?")
            let hold = band(u, 0.08, 0.22, 0.76, 0.90);
            let shift = band(u, 0.46, 0.58, 0.76, 0.88);
            let end_blink = hump(u, 0.82, 0.92);

            pose.roll += (hold * 0.22 - shift * 0.08) * dir * energy;
            pose.yaw += (hold * 0.18 - shift * 0.12) * dir * energy;
            pose.pitch -= hold * 0.06 * energy;
            pose.offset_y -= hold * 1.4 * energy;
            pose.gaze[0] = lerp(pose.gaze[0], (0.45 - shift * 0.75) * dir, hold * 0.88);
            pose.gaze[1] = lerp(pose.gaze[1], -0.16, hold * 0.75);
            pose.eyes.asym = dir * hold * 0.96;
            pose.eyes.brow += hold * 0.22;
            pose.eyes.slit *= 1.0 - hold;
            pose.eyes.blink = if hold > 0.25 && end_blink < 0.1 {
                pose.eyes.blink * 0.15
            } else {
                pose.eyes.blink.max(end_blink)
            };
        }
        IdleMicroAct::SuspiciousPeer => {
            // Lowered flat upper eyelids + slow side-eye scan ("stare...")
            let squint = band(u, 0.06, 0.18, 0.80, 0.92);
            let peer_a = band(u, 0.10, 0.24, 0.48, 0.58);
            let peer_b = band(u, 0.54, 0.66, 0.80, 0.90);

            let gx = (peer_a * 0.92 - peer_b * 0.88) * dir;
            let w = (peer_a + peer_b).clamp(0.0, 1.0);
            pose.gaze[0] = lerp(pose.gaze[0], gx, w * 0.95);
            pose.gaze[1] = lerp(pose.gaze[1], -0.05, squint * 0.75);
            pose.yaw += (peer_a * 0.14 - peer_b * 0.14) * dir * energy;
            pose.pitch += squint * 0.08 * energy;
            pose.offset_y += squint * 1.2 * energy;
            pose.scale_x += squint * 0.03 * energy;
            pose.scale_y -= squint * 0.035 * energy;
            pose.eyes.upper_lid = pose.eyes.upper_lid.max(squint * 0.74);
            pose.eyes.brow += squint * 0.26;
            pose.eyes.slit *= 1.0 - squint;
            if squint > 0.25 {
                pose.eyes.blink *= 0.15;
            }
        }
        IdleMicroAct::StarrySparkle => {
            // Sudden eureka pop with glowing four-point starry eyes (`✦ ✦`)!
            let hold = band(u, 0.10, 0.20, 0.76, 0.90);
            let hop = hump(u, 0.08, 0.36);
            let sway = (u * 2.5 * TAU).sin() * hold;

            pose.offset_y -= (hop * 6.8 + hold * 2.2) * energy;
            pose.scale_x += (-hop * 0.065 + hold * 0.03) * energy;
            pose.scale_y += (hop * 0.095 + hold * 0.04) * energy;
            pose.pitch -= (hold * 0.12 + hop * 0.06) * energy;
            pose.roll += sway * 0.12 * energy;
            pose.yaw += sway * 0.16 * energy;
            pose.gaze[1] = lerp(pose.gaze[1], -0.22, hold * 0.8);
            pose.eyes.star = pose.eyes.star.max(hold);
            pose.eyes.perk = pose.eyes.perk.max(hold * 0.85);
            pose.eyes.slit *= 1.0 - hold;
            if hold > 0.2 {
                pose.eyes.blink = 0.0;
            }
        }
        IdleMicroAct::LaughSquint => {
            // Giggly `> <` squeezed chevron laughing eyes + rapid joyful mini-hops!
            let hold = band(u, 0.08, 0.18, 0.80, 0.92);
            let giggle = (u * 4.5 * PI).sin().abs() * hold;
            let rock = (u * 4.5 * TAU).sin() * hold;

            pose.offset_y -= giggle * 5.2 * energy;
            pose.offset_x += rock * 1.4 * energy;
            pose.roll += rock * 0.14 * energy;
            pose.yaw += rock * 0.18 * energy;
            pose.pitch -= giggle * 0.10 * energy;
            pose.scale_x += (0.045 - giggle * 0.075) * hold * energy;
            pose.scale_y += (-0.04 + giggle * 0.095) * hold * energy;
            pose.eyes.laugh = pose.eyes.laugh.max(hold);
            pose.eyes.slit *= 1.0 - hold;
            if hold > 0.2 {
                pose.eyes.blink = 0.0;
            }
        }
        IdleMicroAct::ShyPuppy => {
            // Bashful pleading puppy eyes (`/ \`) with shy chin tuck & gentle sway!
            let hold = band(u, 0.08, 0.22, 0.78, 0.92);
            let sway = (u * 1.6 * TAU).sin() * hold;

            pose.pitch += hold * 0.13 * energy;
            pose.roll += (sway * 0.14 + hold * 0.07 * dir) * energy;
            pose.yaw += sway * 0.16 * energy;
            pose.offset_y += hold * 1.6 * energy;
            pose.scale_x += hold * 0.03 * energy;
            pose.scale_y -= hold * 0.025 * energy;
            pose.gaze[0] = lerp(pose.gaze[0], -sway * 0.35, hold * 0.75);
            pose.gaze[1] = lerp(pose.gaze[1], -0.28, hold * 0.85);
            pose.eyes.brow = lerp(pose.eyes.brow, -0.92, hold);
            pose.eyes.perk = pose.eyes.perk.max(hold * 0.65);
            pose.eyes.slit *= 1.0 - hold;
        }
        IdleMicroAct::ProudSmug => {
            // Raised lower cheek crescent smile (`◠ ◠`) with poised chin-up nod!
            let hold = band(u, 0.08, 0.20, 0.78, 0.92);
            let nod = (u * 2.0 * TAU).sin() * hold;

            pose.pitch -= (hold * 0.12 - nod * 0.045) * energy;
            pose.yaw += (hold * 0.18 * dir + nod * 0.08) * energy;
            pose.roll += hold * 0.09 * dir * energy;
            pose.offset_y -= (hold * 2.2 + nod.abs() * 1.2) * energy;
            pose.scale_y += hold * 0.04 * energy;
            pose.gaze[0] = lerp(pose.gaze[0], -0.28 * dir, hold * 0.75);
            pose.gaze[1] = lerp(pose.gaze[1], 0.14, hold * 0.7);
            pose.eyes.lower_lid = pose.eyes.lower_lid.max(hold * 0.92);
            pose.eyes.slit *= 1.0 - hold;
            if hold > 0.25 {
                pose.eyes.blink *= 0.2;
            }
        }
        IdleMicroAct::DrowsyYawn => {
            // Heavy sleepy eyelids nodding downward -> brief doze -> sudden wide-eyed wake jolt!
            let doze = band(u, 0.05, 0.24, 0.56, 0.66);
            let nod_drop = smoothstep(0.10, 0.56, u) * (1.0 - smoothstep(0.58, 0.68, u));
            let wake_jolt = hump(u, 0.62, 0.84);
            let wake_look = band(u, 0.68, 0.76, 0.88, 0.96);

            pose.pitch += (nod_drop * 0.28 - wake_jolt * 0.16) * energy;
            pose.roll += (nod_drop * 0.11 * dir - wake_jolt * 0.08 * dir) * energy;
            pose.offset_y += (nod_drop * 2.8 - wake_jolt * 5.8) * energy;
            pose.scale_x += (nod_drop * 0.05 - wake_jolt * 0.065) * energy;
            pose.scale_y += (-nod_drop * 0.055 + wake_jolt * 0.09) * energy;
            pose.yaw += wake_look * 0.24 * dir * energy;
            pose.gaze[0] = lerp(pose.gaze[0], wake_look * 0.72 * dir, wake_look);
            pose.gaze[1] = lerp(
                pose.gaze[1],
                nod_drop * 0.45 - wake_jolt * 0.2,
                (doze + wake_jolt).clamp(0.0, 1.0),
            );

            pose.eyes.upper_lid = pose.eyes.upper_lid.max(doze * 0.82);
            pose.eyes.closed = pose.eyes.closed.max(band(u, 0.34, 0.44, 0.56, 0.64));
            pose.eyes.perk = pose
                .eyes
                .perk
                .max((wake_jolt * 1.25 + wake_look * 0.5).min(1.35));
            if wake_jolt > 0.15 {
                pose.eyes.blink = 0.0;
                pose.eyes.slit = 0.0;
            }
        }
        IdleMicroAct::HeartAdmire => {
            // Plump heart eyes (`♥ ♥`) with happy floating sway and warm heartbeat pulse!
            let hold = band(u, 0.10, 0.22, 0.78, 0.90);
            let sway = (u * 2.0 * TAU).sin() * hold;
            let pulse = (u * 3.0 * PI).sin().abs().powi(2) * hold;

            pose.roll += sway * 0.15 * energy;
            pose.yaw += sway * 0.14 * energy;
            pose.pitch -= hold * 0.08 * energy;
            pose.offset_y -= (hold * 2.5 + pulse * 2.2) * energy;
            pose.scale_x += pulse * 0.06 * energy;
            pose.scale_y += pulse * 0.06 * energy;
            pose.gaze[0] = lerp(pose.gaze[0], sway * 0.22, hold * 0.7);
            pose.gaze[1] = lerp(pose.gaze[1], -0.14, hold * 0.75);
            pose.eyes.heart = pose.eyes.heart.max(hold);
            pose.eyes.slit *= 1.0 - hold;
            if hold > 0.2 {
                pose.eyes.blink = 0.0;
            }
        }
    }
}

fn compute_idle_pose_for_personality(
    personality: BotIdlePersonality,
    t: f32,
    phase: f32,
    seed: u32,
) -> AvatarPose {
    let mut pose = compute_idle_pose(t, phase, seed);
    match personality {
        BotIdlePersonality::Default => {}
        BotIdlePersonality::GentleRoll => {
            // Orb: warm pendulum rolling + cozy bounce
            let roll_wave = (t * 1.15 + phase).sin();
            let bob = (t * 2.1 + phase).cos();
            pose.roll = roll_wave * 0.11;
            pose.yaw = roll_wave * 0.15 + pose.gaze[0] * 0.10;
            pose.offset_x = roll_wave * 1.1;
            pose.offset_y = bob * 1.6;
            pose.scale_x = 1.0 - bob * 0.016;
            pose.scale_y = 1.0 + bob * 0.020;
        }
        BotIdlePersonality::PillBounce => {
            // Capsule: jaunty diagonal tilt (-9° base) + buoyant jelly pulse
            let bob = (t * 2.4 + phase).sin();
            pose.roll = -0.15 + (t * 1.55 + phase).sin() * 0.07;
            pose.yaw = (t * 1.05 + phase).sin() * 0.13 + pose.gaze[0] * 0.10;
            pose.offset_y = bob * 1.6;
            pose.scale_x = 1.0 - bob * 0.022;
            pose.scale_y = 1.0 + bob * 0.026;
        }
        BotIdlePersonality::CuriousTilt => {
            // Kitty: attentive cat-like baseline poise + purring breath
            let purr = (t * 2.1 + phase).sin();
            pose.roll = (t * 0.95 + phase).sin() * 0.07 + purr * 0.02;
            pose.yaw = (t * 0.85 + phase).sin() * 0.12 + pose.gaze[0] * 0.12;
            pose.pitch = -0.025 + (t * 1.2 + phase).sin() * 0.035;
            pose.offset_y = purr * 1.25;
            pose.scale_x = 1.0 - purr * 0.014;
            pose.scale_y = 1.0 + purr * 0.017;
        }
        BotIdlePersonality::PuppyWag => {
            // Puppy: cheerful energetic wagging wiggle baseline
            let wag = (t * 4.8 + phase).sin();
            pose.yaw = wag * 0.12 + pose.gaze[0] * 0.10;
            pose.roll = wag * 0.075;
            pose.offset_x = wag * 0.8;
            pose.offset_y = (t * 2.3 + phase).sin() * 1.1;
        }
        BotIdlePersonality::SleepyFloat => {
            // Cloud: slow dreamy drift + gentle drowsiness
            let drift = (t * 0.72 + phase).sin();
            let drowsy = 0.5 + 0.5 * (t * 0.48 + phase * 1.4).sin();
            pose.yaw = drift * 0.10;
            pose.pitch = 0.04 + drowsy * 0.035;
            pose.roll = (t * 0.55 + phase).cos() * 0.05;
            pose.offset_x = drift * 1.1;
            pose.offset_y = (t * 0.95 + phase).sin() * 2.4;
            pose.scale_x = 1.0 + (t * 0.95 + phase).cos() * 0.018;
            pose.scale_y = 1.0 - (t * 0.95 + phase).cos() * 0.018;
            pose.eyes.slit = pose.eyes.slit.max(0.28 + drowsy * 0.30);
        }
        BotIdlePersonality::BouncyHop => {
            // Sprout: lively springy baseline pulse
            let spring = (t * 2.5 + phase).sin();
            pose.offset_y = -spring.abs() * 1.9;
            pose.scale_x = 1.0 - spring.abs() * 0.024;
            pose.scale_y = 1.0 + spring.abs() * 0.03;
            pose.roll = (t * 1.8 + phase).sin() * 0.06;
        }
        BotIdlePersonality::HappySway => {
            // Star: sunny rhythmic sway baseline
            let sway = (t * 1.5 + phase).sin();
            pose.yaw = sway * 0.16;
            pose.roll = sway * 0.085;
            pose.offset_x = sway * 0.9;
            pose.offset_y = -(t * 3.0 + phase).sin().abs() * 1.5;
        }
        BotIdlePersonality::StepScan => {
            // Cube: crisp quantized robotic poise
            let slot = (t / 2.2).floor() as u32;
            let u = (t / 2.2).fract();
            let step_e = smoothstep(0.0, 0.16, u);
            let prev_a = (hash_noise(seed ^ 0x7171, slot) * 2.0 - 1.0) * 0.22;
            let next_a = (hash_noise(seed ^ 0x7171, slot + 1) * 2.0 - 1.0) * 0.22;
            let yaw = lerp(prev_a, next_a, step_e);
            pose.yaw = yaw;
            pose.pitch = (t * 0.9 + phase).sin() * 0.035;
            pose.roll = yaw * 0.10;
            pose.offset_y = (t * 1.8 + phase).sin() * 0.85;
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
            pose.scale_x = 1.0 + pulse * 0.055;
            pose.scale_y = 1.0 + pulse * 0.055;
            pose.offset_y = (t * 1.4 + phase).sin() * 1.3 - pulse * 1.2;
            pose.roll = (t * 1.0 + phase).sin() * 0.05;
        }
        BotIdlePersonality::Figure8 => {
            // Sprite: airy figure-8 Lissajous hover
            let s1 = (t * 1.05 + phase).sin();
            let s2 = (t * 2.1 + phase * 2.0).sin();
            pose.offset_x = s1 * 2.2;
            pose.offset_y = s2 * 2.0;
            pose.yaw = s1 * 0.18;
            pose.roll = -s1 * 0.08;
            pose.pitch = s2 * 0.05;
        }
        BotIdlePersonality::Jelly => {
            // Drop: elastic jelly breathing squash & stretch
            let wave = (t * 2.25 + phase).sin();
            pose.scale_x = 1.0 - wave * 0.045;
            pose.scale_y = 1.0 + wave * 0.052;
            pose.offset_y = -wave * 1.6;
            pose.roll = (t * 1.15 + phase).cos() * 0.05;
        }
        BotIdlePersonality::CloverRoll => {
            // Clover: lighthearted rolling sway
            let sway = (t * 1.35 + phase).sin();
            pose.roll = sway * 0.10;
            pose.yaw = sway * 0.14;
            pose.offset_x = sway * 0.9;
            pose.offset_y = (t * 2.7 + phase).cos() * 1.2;
        }
        BotIdlePersonality::CalmNod => {
            // Crown: composed chin-up nod with regal steadiness
            let nod = (t * 1.05 + phase).sin();
            pose.yaw = (t * 0.62 + phase).sin() * 0.12;
            pose.pitch = -0.04 + nod * 0.05;
            pose.roll = (t * 0.62 + phase).cos() * 0.03;
            pose.offset_y = nod * 1.1;
        }
        BotIdlePersonality::CozyRock => {
            // Mug: cozy gentle rocking tilt
            let rock = (t * 1.25 + phase).sin();
            pose.roll = rock * 0.08;
            pose.yaw = rock * 0.10;
            pose.offset_y = (t * 2.5 + phase).cos() * 0.95;
            pose.scale_x = 1.0 + (t * 1.25 + phase).cos() * 0.012;
            pose.scale_y = 1.0 - (t * 1.25 + phase).cos() * 0.012;
        }
        BotIdlePersonality::Levitate => {
            // Crystal: serene slow levitation with subtle 3D facet turn
            let float_y = (t * 1.1 + phase).sin();
            let turn = (t * 0.65 + phase).sin();
            pose.offset_y = float_y * 2.6;
            pose.yaw = turn * 0.22;
            pose.pitch = -0.035 + (t * 0.85 + phase).cos() * 0.04;
            pose.roll = turn * 0.035;
        }
    }

    // Layer chained expressive micro-acts seamlessly over the baseline personality.
    apply_idle_micro_act(&mut pose, personality, t, seed);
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
            brow: 0.48 + ribbon_env * 0.18,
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
            slit: 0.42 + sigh * 0.18,
            upper_lid: 0.46 + sigh * 0.24,
            brow: -0.28 - sigh * 0.18,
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
    // followed by a joyful starry-eyed bounce & smiling rest before repeating.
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

    let star_flash = band(u, 0.44, 0.50, 0.68, 0.76);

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
            star: star_flash,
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

/// Number of distinct ribbon-free celebratory reactions available for [`AvatarMood::Cheering`].
pub const CHEER_REACTION_COUNT: u32 = 8;

/// Applies one of [`CHEER_REACTION_COUNT`] clean, ribbon-free celebratory greeting
/// reactions selected from `seed`.
///
/// Designed around a smooth `1.85s` beat starting cleanly at `t = 0.0` (while
/// remaining periodic if held longer), so every selection or pet interaction can
/// play a distinct, lively reaction without orbiting rings or visual clutter.
fn apply_cheering_reaction(pose: &mut AvatarPose, t: f32, seed: u32) {
    let variant = seed % CHEER_REACTION_COUNT;
    let dir = if ((seed / CHEER_REACTION_COUNT) & 1) == 0 {
        1.0_f32
    } else {
        -1.0_f32
    };
    let cycle = 1.85_f32;
    let u = (t / cycle).rem_euclid(1.0);
    let env = band(u, 0.0, 0.09, 0.90, 1.0);

    // Clear ambient idle eye overlays so the chosen reaction reads crisply.
    pose.eyes = EyeLook::default();
    pose.gaze = [0.0, -0.06];

    match variant {
        // 0: StarryHop — joyful double hop with bright ✦ ✦ starry eyes & happy ^ ^ landing.
        0 => {
            let hop1 = hump(u, 0.04, 0.44);
            let hop2 = hump(u, 0.46, 0.86);
            let lift = hop1 * 9.2 + hop2 * 6.8;
            let squash = hump(u, 0.40, 0.50) * 0.9 + hump(u, 0.82, 0.94) * 0.55;

            pose.offset_x = (hop1 - hop2) * 1.6 * dir;
            pose.offset_y = -lift + squash * 2.2;
            pose.yaw = (hop1 * 0.34 - hop2 * 0.32) * dir;
            pose.pitch = -0.10 * env - (hop1 + hop2) * 0.05;
            pose.roll = (hop1 * 0.14 - hop2 * 0.13) * dir;
            pose.scale_x = 1.0 - (hop1 * 0.08 + hop2 * 0.06) + squash * 0.09;
            pose.scale_y = 1.0 + (hop1 * 0.12 + hop2 * 0.09) - squash * 0.09;
            pose.eyes.star = band(u, 0.08, 0.16, 0.50, 0.60);
            pose.eyes.arc = band(u, 0.46, 0.56, 0.92, 1.0).max(0.95 * (1.0 - pose.eyes.star));
        }
        // 1: TwirlSalute — airy 360° celebratory spin with joyful landing bounce.
        1 => {
            let spin_u = smoothstep(0.05, 0.66, u);
            let spin_lift = hump(u, 0.05, 0.66);
            let land_hop = hump(u, 0.68, 0.94);

            pose.offset_x = 0.0;
            pose.offset_y = -(spin_lift * 8.2 + land_hop * 3.6);
            pose.yaw = spin_u * TAU * dir;
            pose.pitch = -(spin_lift * 0.11 + land_hop * 0.07);
            pose.roll = spin_lift * 0.15 * dir;
            pose.scale_x = 1.0 - spin_lift * 0.06 + land_hop * 0.04;
            pose.scale_y = 1.0 + spin_lift * 0.095 - land_hop * 0.03;
            pose.eyes.perk = hump(u, 0.03, 0.30) * 0.9;
            pose.eyes.arc = band(u, 0.52, 0.64, 0.92, 1.0);
        }
        // 2: GiggleShimmy — squeezed `> <` laughing chevrons + rapid playful shimmy & mini-hops.
        2 => {
            let giggle = (u * 4.0 * PI).sin().abs() * env;
            let shimmy = (u * 4.0 * TAU).sin() * env;

            pose.offset_x = shimmy * 2.4 * dir;
            pose.offset_y = -giggle * 5.8;
            pose.yaw = shimmy * 0.26 * dir;
            pose.pitch = -0.09 * giggle;
            pose.roll = shimmy * 0.16 * dir;
            pose.scale_x = 1.0 + (0.045 - giggle * 0.085) * env;
            pose.scale_y = 1.0 + (-0.04 + giggle * 0.105) * env;
            pose.eyes.laugh = band(u, 0.04, 0.14, 0.86, 0.96);
            pose.eyes.arc = (1.0 - pose.eyes.laugh) * env * 0.85;
        }
        // 3: HeartFloat — plump ♥ ♥ heart eyes with double heartbeat pulse & affectionate sway.
        3 => {
            let sway = (u * 2.0 * TAU).sin() * env;
            let pulse = (u * 3.0 * PI).sin().abs().powi(2) * env;

            pose.offset_x = sway * 1.9 * dir;
            pose.offset_y = -(env * 3.2 + pulse * 3.4);
            pose.yaw = sway * 0.20 * dir;
            pose.pitch = -0.09 * env;
            pose.roll = sway * 0.15 * dir;
            pose.scale_x = 1.0 + pulse * 0.075;
            pose.scale_y = 1.0 + pulse * 0.075;
            pose.gaze = [sway * 0.24 * dir, -0.14];
            pose.eyes.heart = band(u, 0.06, 0.16, 0.84, 0.96);
            pose.eyes.arc = (1.0 - pose.eyes.heart) * env * 0.8;
        }
        // 4: WinkBow — cheeky single-eye wink + wide sparkling opposite eye + jaunty head tilt & bob.
        4 => {
            let hold = band(u, 0.06, 0.18, 0.78, 0.94);
            let pop = hump(u, 0.06, 0.34);
            let bob = hump(u, 0.42, 0.76);

            pose.offset_x = hold * 1.4 * dir;
            pose.offset_y = -(pop * 5.2 + hold * 2.0 - bob * 1.4);
            pose.yaw = -hold * 0.24 * dir;
            pose.pitch = -pop * 0.09 + bob * 0.14;
            pose.roll = hold * 0.22 * dir;
            pose.scale_x = 1.0 - pop * 0.055 + bob * 0.04;
            pose.scale_y = 1.0 + pop * 0.08 - bob * 0.045;
            pose.gaze = [-0.24 * dir, -0.10];
            pose.eyes.wink = dir * hold;
            pose.eyes.perk = hold * 0.95;
        }
        // 5: JellyBoing — elastic anticipation crouch -> high springy boing -> squishy rebound!
        5 => {
            let crouch = hump(u, 0.0, 0.20);
            let boing = hump(u, 0.18, 0.62);
            let squish = hump(u, 0.58, 0.76);
            let rebound = hump(u, 0.74, 0.96);

            pose.offset_x = (boing * 1.2 - rebound * 1.0) * dir;
            pose.offset_y = crouch * 3.0 - boing * 10.6 + squish * 2.8 - rebound * 4.4;
            pose.yaw = (boing * 0.20 - rebound * 0.18) * dir;
            pose.pitch = crouch * 0.11 - boing * 0.12 - rebound * 0.06;
            pose.roll = (boing * 0.10 - rebound * 0.09) * dir;
            pose.scale_x = 1.0 + crouch * 0.13 - boing * 0.10 + squish * 0.12 - rebound * 0.05;
            pose.scale_y = 1.0 - crouch * 0.13 + boing * 0.15 - squish * 0.12 + rebound * 0.07;
            pose.eyes.perk = (crouch * 0.6 + hump(u, 0.16, 0.42) * 1.15).min(1.25);
            pose.eyes.arc = band(u, 0.36, 0.48, 0.92, 1.0);
        }
        // 6: ProudNod — chin-up proud crescent smile (`◠ ◠`) + confident swagger double nod.
        6 => {
            let nod1 = hump(u, 0.12, 0.44);
            let nod2 = hump(u, 0.48, 0.80);
            let sway = (u * 2.0 * TAU).sin() * env;

            pose.offset_x = sway * 1.8 * dir;
            pose.offset_y = -(env * 2.4 + nod1 * 2.6 + nod2 * 2.0);
            pose.yaw = (0.20 * env + sway * 0.14) * dir;
            pose.pitch = -0.14 * env + (nod1 + nod2) * 0.16;
            pose.roll = (0.10 * env + sway * 0.08) * dir;
            pose.scale_x = 1.0 - (nod1 + nod2) * 0.02;
            pose.scale_y = 1.0 + env * 0.045 + (nod1 + nod2) * 0.025;
            pose.gaze = [-0.26 * dir, 0.12];
            pose.eyes.lower_lid = band(u, 0.06, 0.18, 0.84, 0.96) * 0.94;
        }
        // 7: CuriousGreeting — playful alternating head-tilt wave with wide eager -> happy eyes!
        _ => {
            let tilt_a = band(u, 0.04, 0.16, 0.42, 0.52);
            let tilt_b = band(u, 0.48, 0.60, 0.82, 0.94);
            let hop_a = hump(u, 0.06, 0.34);
            let hop_b = hump(u, 0.50, 0.78);

            pose.offset_x = (tilt_a - tilt_b) * 2.1 * dir;
            pose.offset_y = -(hop_a * 4.4 + hop_b * 3.8 + env * 1.4);
            pose.yaw = (tilt_a * 0.24 - tilt_b * 0.24) * dir;
            pose.pitch = -0.09 * env;
            pose.roll = (tilt_a * 0.22 - tilt_b * 0.22) * dir;
            pose.scale_x = 1.0 + env * 0.04 - (hop_a + hop_b) * 0.045;
            pose.scale_y = 1.0 + env * 0.05 + (hop_a + hop_b) * 0.065;
            pose.gaze = [(tilt_a * 0.35 - tilt_b * 0.35) * dir, -0.12];
            pose.eyes.perk = tilt_a * 1.1;
            pose.eyes.arc = tilt_b * 0.98;
        }
    }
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
            wink: lerp(from.eyes.wink, to.eyes.wink, ease),
            laugh: lerp(from.eyes.laugh, to.eyes.laugh, ease),
            star: lerp(from.eyes.star, to.eyes.star, ease),
            heart: lerp(from.eyes.heart, to.eyes.heart, ease),
            brow: lerp(from.eyes.brow, to.eyes.brow, ease),
            upper_lid: lerp(from.eyes.upper_lid, to.eyes.upper_lid, ease),
            lower_lid: lerp(from.eyes.lower_lid, to.eyes.lower_lid, ease),
            asym: lerp(from.eyes.asym, to.eyes.asym, ease),
            ring: lerp(from.eyes.ring, to.eyes.ring, ease),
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
