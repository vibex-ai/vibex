//! Floating Bot Companion Pill MVP for Vibex Bot Live Co-Pilot.
//!
//! Designed strictly per `docs/specs/surfaces/bot-live-copilot.md` §3 and the
//! GPUI Kit Design Guides:
//! - Semantic `SpaceTheme` tokens + Bot `tile_color` identity (zero raw hex literals);
//! - State communicated by three cues (status dot + localized label + 3D volumetric avatar);
//! - Collapsed Pill shows the 30 fps 3D Bot avatar whose `GazeTarget` tracks the
//!   user's pointer, Bot name + live phase phrase, and 3 always-visible controls
//!   (Mic toggle, Pause/Resume, Expand/Collapse);
//! - Expanded Drawer reveals the 3-mode segmented control (`Guide` / `Co-op` /
//!   `Show me`), inline anti-spoof Confirm Pill (when pending), bounded live
//!   transcript strip, hybrid text composer, conditional linked Worker strip,
//!   and footer capture scope + `End co-pilot` action;
//! - Zero trailing ellipses (`…` / `...`) on any command button or label.

use std::sync::{Arc, Mutex};

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    BotAvatar, BotExpressionState, BotId, BotLiveCaptureScope, BotLiveCoPilotMode,
    BotLiveCoPilotPhase, BotLiveCoPilotSnapshot, BotLiveTranscriptRole, VibexSessionId,
};
use vibex_ui::bot_avatar::{AvatarMood, AvatarMotionState, GazeTarget};

use crate::avatar::{bot_avatar_live_passive_motion, use_avatar_clock};
use crate::bridge::{BotSpaceAppearance, BotSpaceLocale, BotSpaceThemePalette};
use crate::icons;
use crate::theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha};

/// Collapsed companion capsule geometry (logical px, scaling cleanly with font zoom).
pub const PILL_COLLAPSED_WIDTH_PX: f32 = 276.0;
pub const PILL_COLLAPSED_HEIGHT_PX: f32 = 54.0;
/// Expanded companion drawer geometry (logical px).
pub const PILL_EXPANDED_WIDTH_PX: f32 = 336.0;
pub const PILL_EXPANDED_HEIGHT_PX: f32 = 372.0;
/// Maximum transcript entries kept in the companion drawer buffer.
pub const PILL_MAX_TRANSCRIPT_LINES: usize = 24;

/// One bounded live transcript line rendered inside the expanded companion drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLivePillTranscriptLine {
    pub role: BotLiveTranscriptRole,
    pub text: String,
    pub is_final: bool,
}

/// Authoritative presentation snapshot pushed from `apps/desktop` to the
/// Floating Bot Companion Pill.
#[derive(Clone, PartialEq)]
pub struct BotLivePillSnapshot {
    pub locale: BotSpaceLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<BotSpaceThemePalette>,
    pub appearance: BotSpaceAppearance,
    pub bot_id: BotId,
    pub bot_name: String,
    pub avatar: BotAvatar,
    pub live: Option<BotLiveCoPilotSnapshot>,
    pub transcript: Vec<BotLivePillTranscriptLine>,
    pub expanded: bool,
    pub status_error: Option<String>,
    /// Normalized pointer gaze vector (`-1.0..=1.0`, `-1.0..=1.0`) derived from
    /// `DeicticPointerContext` so the 3D Bot avatar tracks where the owner points.
    pub pointer_gaze: Option<(f32, f32)>,
}

impl Default for BotLivePillSnapshot {
    fn default() -> Self {
        Self {
            locale: BotSpaceLocale::En,
            dark_mode: false,
            theme_palette: None,
            appearance: BotSpaceAppearance::default(),
            bot_id: BotId::new(),
            bot_name: "Bot".to_string(),
            avatar: BotAvatar::default(),
            live: None,
            transcript: Vec::new(),
            expanded: false,
            status_error: None,
            pointer_gaze: None,
        }
    }
}

impl BotLivePillSnapshot {
    pub fn theme(&self) -> SpaceTheme {
        self.theme_palette
            .map(SpaceTheme::from_palette)
            .unwrap_or_else(|| SpaceTheme::for_mode(self.dark_mode))
    }

    pub fn push_transcript(&mut self, role: BotLiveTranscriptRole, text: String, is_final: bool) {
        if text.is_empty() || (is_final && text.trim().is_empty()) {
            return;
        }
        if let Some(last) = self.transcript.last_mut()
            && last.role == role
            && !last.is_final
        {
            if is_final {
                last.text = text.trim().to_string();
                last.is_final = true;
            } else {
                last.text.push_str(&text);
            }
            return;
        }
        let stored_text = if is_final {
            text.trim().to_string()
        } else {
            text
        };
        self.transcript.push(BotLivePillTranscriptLine {
            role,
            text: stored_text,
            is_final,
        });
        if self.transcript.len() > PILL_MAX_TRANSCRIPT_LINES {
            let excess = self.transcript.len() - PILL_MAX_TRANSCRIPT_LINES;
            self.transcript.drain(0..excess);
        }
    }
}

/// Typed commands emitted from [`BotLivePillRoot`] to the GPUI host (`apps/desktop`),
/// which forwards every mutation strictly through `BackendFacade::bot()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotLivePillCommand {
    SetExpanded(bool),
    ToggleMute(bool),
    SetMode(BotLiveCoPilotMode),
    SetCaptureScope(BotLiveCaptureScope),
    Pause,
    Resume,
    HardStop,
    EndCoPilot,
    SendText(String),
    ResolveConfirm { request_id: String, approved: bool },
    ReplayDemo,
    SaveDemoToMemory,
    ClearDemo,
    OpenWorkerSession(VibexSessionId),
    CloseWindow,
}

/// Bidirectional bridge between `apps/desktop`'s floating GPUI window and
/// [`BotLivePillRoot`].
pub struct BotLivePillBridge {
    latest: Mutex<BotLivePillSnapshot>,
    snapshot_tx: Mutex<Option<mpsc::UnboundedSender<BotLivePillSnapshot>>>,
    command_tx: mpsc::UnboundedSender<BotLivePillCommand>,
}

impl BotLivePillBridge {
    pub fn new(
        initial: BotLivePillSnapshot,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<BotLivePillCommand>) {
        let (command_tx, command_rx) = mpsc::unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            snapshot_tx: Mutex::new(None),
            command_tx,
        });
        (bridge, command_rx)
    }

    pub fn latest_snapshot(&self) -> BotLivePillSnapshot {
        self.latest
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn push_snapshot(&self, snapshot: BotLivePillSnapshot) {
        *self.latest.lock().unwrap_or_else(|p| p.into_inner()) = snapshot.clone();
        if let Some(tx) = self
            .snapshot_tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            let _ = tx.unbounded_send(snapshot);
        }
    }

    pub fn subscribe_snapshots(&self) -> mpsc::UnboundedReceiver<BotLivePillSnapshot> {
        let (tx, rx) = mpsc::unbounded();
        let current = self.latest_snapshot();
        let _ = tx.unbounded_send(current);
        *self.snapshot_tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        rx
    }

    pub fn send(&self, cmd: BotLivePillCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }
}

/// Maps runtime [`BotLiveCoPilotPhase`] to the three-cue presentation tuple:
/// `(expression, motion_state, mood, status_label)`.
pub fn live_phase_presentation(
    phase: BotLiveCoPilotPhase,
    speaking: bool,
    locale: BotSpaceLocale,
) -> (
    BotExpressionState,
    AvatarMotionState,
    AvatarMood,
    &'static str,
) {
    match phase {
        BotLiveCoPilotPhase::Connecting => (
            BotExpressionState::Waiting,
            AvatarMotionState::Thinking,
            AvatarMood::Neutral,
            locale.tr("Connecting", "连接中", "連線中"),
        ),
        BotLiveCoPilotPhase::Listening => (
            BotExpressionState::Idle,
            if speaking {
                AvatarMotionState::Working
            } else {
                AvatarMotionState::Idle
            },
            if speaking {
                AvatarMood::Eager
            } else {
                AvatarMood::Neutral
            },
            if speaking {
                locale.tr("Speaking", "回应中", "回應中")
            } else {
                locale.tr("Listening", "倾听中", "傾聽中")
            },
        ),
        BotLiveCoPilotPhase::Watching => (
            BotExpressionState::Waiting,
            AvatarMotionState::Waiting,
            AvatarMood::Eager,
            locale.tr(
                "Yielded · watching",
                "已礼让 · 看你操作",
                "已禮讓 · 看你操作",
            ),
        ),
        BotLiveCoPilotPhase::Acting => (
            BotExpressionState::Working,
            AvatarMotionState::Working,
            AvatarMood::Neutral,
            locale.tr("Acting on desktop", "协同操作中", "協同操作中"),
        ),
        BotLiveCoPilotPhase::Guide => (
            BotExpressionState::Idle,
            AvatarMotionState::Idle,
            AvatarMood::Neutral,
            locale.tr("Guide only", "只指不点", "只指不點"),
        ),
        BotLiveCoPilotPhase::AwaitingConfirm => (
            BotExpressionState::NeedsYou,
            AvatarMotionState::Blocked,
            AvatarMood::Neutral,
            locale.tr("Waiting for confirmation", "等待确认", "等待確認"),
        ),
        BotLiveCoPilotPhase::Paused => (
            BotExpressionState::Paused,
            AvatarMotionState::Paused,
            AvatarMood::Neutral,
            locale.tr("Paused", "已暂停", "已暫停"),
        ),
        BotLiveCoPilotPhase::Stopped => (
            BotExpressionState::Paused,
            AvatarMotionState::Paused,
            AvatarMood::Neutral,
            locale.tr("Stopped", "已急停", "已急停"),
        ),
    }
}

/// Computes normalized eye gaze (`-1.0..=1.0`) from logical desktop pointer coordinates.
pub fn pointer_to_gaze(point: (f64, f64), viewport: (f64, f64)) -> GazeTarget {
    let vw = viewport.0.max(1.0);
    let vh = viewport.1.max(1.0);
    let nx = ((point.0 / vw) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
    let ny = ((point.1 / vh) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32;
    GazeTarget { x: nx, y: ny }
}

fn phase_dot_color(phase: BotLiveCoPilotPhase, theme: SpaceTheme) -> Hsla {
    match phase {
        BotLiveCoPilotPhase::Listening => theme.success,
        BotLiveCoPilotPhase::Watching | BotLiveCoPilotPhase::Connecting => theme.warning,
        BotLiveCoPilotPhase::Acting | BotLiveCoPilotPhase::Guide => theme.primary,
        BotLiveCoPilotPhase::AwaitingConfirm => theme.danger,
        BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped => theme.fg_muted,
    }
}

fn mode_label(mode: BotLiveCoPilotMode, locale: BotSpaceLocale) -> &'static str {
    match mode {
        BotLiveCoPilotMode::Guide => locale.tr("Guide", "只指不点", "只指不點"),
        BotLiveCoPilotMode::CoOp => locale.tr("Co-op", "协同操作", "協同操作"),
        BotLiveCoPilotMode::Demonstrate => locale.tr("Show me", "看我示范", "看我示範"),
    }
}

fn capture_scope_label(scope: BotLiveCaptureScope, locale: BotSpaceLocale) -> &'static str {
    match scope {
        BotLiveCaptureScope::ActiveWindow => locale.tr("Active window", "当前窗口", "目前視窗"),
        BotLiveCaptureScope::Display => locale.tr("Full display", "整个屏幕", "整個螢幕"),
        BotLiveCaptureScope::VirtualDesktop => {
            locale.tr("Virtual desktop", "隔离虚拟桌面", "隔離虛擬桌面")
        }
    }
}

/// Embedded Native Shell root for the frameless Floating Bot Companion Pill window.
#[component]
pub fn BotLivePillRoot() -> impl IntoElement {
    let bridge: Arc<BotLivePillBridge> = engine_context::<Arc<BotLivePillBridge>>()
        .map(|ctx| (*ctx).clone())
        .unwrap_or_else(|| BotLivePillBridge::new(BotLivePillSnapshot::default()).0);

    let snapshot = signal(bridge.latest_snapshot());
    let draft_text = signal(String::new());
    let avatar_clock = use_avatar_clock();

    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });

    view()
        .size_full()
        .style_with(move |s| {
            let weight = snapshot.with(|snap| snap.appearance.clamped_interface_font_weight());
            s.font_weight(FontWeight(weight))
        })
        .child(dynamic(move || {
            let snap = snapshot.get();
            let theme = snap.theme();
            let pal = bot_palette(snap.avatar.tile_color, theme.dark);
            let locale = snap.locale;
            let live = snap.live.as_ref();

            let phase = live
                .map(|l| l.phase)
                .unwrap_or(BotLiveCoPilotPhase::Connecting);
            let speaking = live.is_some_and(|l| l.speaking);
            let muted = live.is_some_and(|l| l.muted);
            let mode = live.map(|l| l.mode).unwrap_or(BotLiveCoPilotMode::CoOp);
            let capture_scope = live
                .map(|l| l.capture_scope)
                .unwrap_or(BotLiveCaptureScope::ActiveWindow);
            let is_paused_or_stopped = matches!(
                phase,
                BotLiveCoPilotPhase::Paused | BotLiveCoPilotPhase::Stopped
            );
            let (expr, motion_state, mood, status_label) =
                live_phase_presentation(phase, speaking, locale);
            let dot_color = phase_dot_color(phase, theme);

            let gaze = snap
                .pointer_gaze
                .map(|(x, y)| GazeTarget { x, y })
                .or_else(|| {
                    live.and_then(|l| l.latest_pointer.as_ref())
                        .map(|ptr| pointer_to_gaze(ptr.point, (1920.0, 1080.0)))
                });

            let surface_radius = if snap.expanded { px(16.0) } else { px(999.0) };

            let mut container = view()
                .size_full()
                .rounded(surface_radius)
                .bg(with_alpha(theme.surface_elevated, 0.96))
                .border(px(1.0))
                .border_color(theme.border)
                .shadow_lg()
                .overflow_hidden()
                .flex_col();

            // -----------------------------------------------------------------
            // 1. Collapsed Companion Pill Header Row (always visible)
            // -----------------------------------------------------------------
            let mut dot = view()
                .size(px(7.0))
                .rounded_full()
                .bg(dot_color)
                .flex_shrink_0();
            if matches!(
                phase,
                BotLiveCoPilotPhase::Listening | BotLiveCoPilotPhase::Acting
            ) && !crate::effective_reduce_motion()
            {
                dot = dot.animate_pulse();
            }

            let bridge_mute = bridge.clone();
            let bridge_pause = bridge.clone();
            let bridge_expand = bridge.clone();
            let next_expanded = !snap.expanded;

            let header_row = view()
                .w_full()
                .h(px(PILL_COLLAPSED_HEIGHT_PX))
                .px(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                // Leading: 3D Volumetric Bot Avatar tracking user pointer
                .child(bot_avatar_live_passive_motion(
                    snap.bot_id.as_str(),
                    &snap.avatar,
                    expr,
                    motion_state,
                    mood,
                    gaze,
                    34.0,
                    theme.dark,
                    matches!(phase, BotLiveCoPilotPhase::Acting),
                    avatar_clock,
                ))
                // Center: 2-line compact identity + status phrase (click toggles drawer)
                .child(
                    button()
                        .on_press(move || {
                            bridge_expand.send(BotLivePillCommand::SetExpanded(next_expanded));
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .items_start()
                        .justify_center()
                        .gap(px(1.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(dot)
                                .child(
                                    text(snap.bot_name.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(status_label)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                // Trailing: 3 always-visible icon buttons (Mic, Pause/Resume, Expand)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(
                            button()
                                .on_press(move || {
                                    bridge_mute.send(BotLivePillCommand::ToggleMute(!muted));
                                })
                                .size(px(28.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(if muted {
                                    with_alpha(theme.danger, 0.14)
                                } else {
                                    theme.surface_subtle
                                })
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    svg(if muted {
                                        icons::mic_off()
                                    } else {
                                        icons::mic()
                                    })
                                    .size(px(14.0))
                                    .text_color(if muted {
                                        theme.danger
                                    } else {
                                        theme.fg_secondary
                                    }),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    if is_paused_or_stopped {
                                        bridge_pause.send(BotLivePillCommand::Resume);
                                    } else {
                                        bridge_pause.send(BotLivePillCommand::Pause);
                                    }
                                })
                                .size(px(28.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(if is_paused_or_stopped {
                                    pal.soft_tint
                                } else {
                                    theme.surface_subtle
                                })
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    svg(if is_paused_or_stopped {
                                        icons::play()
                                    } else {
                                        icons::pause()
                                    })
                                    .size(px(13.0))
                                    .text_color(
                                        if is_paused_or_stopped {
                                            pal.accent
                                        } else {
                                            theme.fg_secondary
                                        },
                                    ),
                                ),
                        )
                        .child({
                            let bridge_toggle = bridge.clone();
                            button()
                                .on_press(move || {
                                    bridge_toggle
                                        .send(BotLivePillCommand::SetExpanded(next_expanded));
                                })
                                .size(px(28.0))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(theme.surface_subtle)
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    svg(if snap.expanded {
                                        icons::chevron_up()
                                    } else {
                                        icons::chevron_down()
                                    })
                                    .size(px(14.0))
                                    .text_color(theme.fg_secondary),
                                )
                        }),
                );

            container = container.child(header_row);

            if !snap.expanded {
                return container.into_element();
            }

            // -----------------------------------------------------------------
            // 2. Expanded Companion Drawer
            // -----------------------------------------------------------------
            let mut body = view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .px(px(12.0))
                .pb(px(10.0))
                .pt(px(8.0))
                .border_t(px(1.0))
                .border_color(theme.border_subtle)
                .flex_col()
                .gap(px(10.0));

            // 2a. 3-Mode Segmented Control (`Guide` | `Co-op` | `Show me`)
            let modes = [
                BotLiveCoPilotMode::Guide,
                BotLiveCoPilotMode::CoOp,
                BotLiveCoPilotMode::Demonstrate,
            ];
            let mut mode_track = view()
                .w_full()
                .p(px(2.0))
                .rounded(px(9.0))
                .bg(theme.pill_track)
                .flex_row()
                .items_center()
                .gap(px(2.0));
            for m in modes {
                let selected = mode == m;
                let bridge_mode = bridge.clone();
                mode_track = mode_track.child(
                    button()
                        .on_press(move || {
                            bridge_mode.send(BotLivePillCommand::SetMode(m));
                        })
                        .flex_1()
                        .h(px(26.0))
                        .rounded(px(7.0))
                        .items_center()
                        .justify_center()
                        .bg(if selected {
                            theme.surface_elevated
                        } else {
                            Hsla::transparent_black()
                        })
                        .hover(move |s| {
                            s.bg(if selected {
                                theme.surface_elevated
                            } else {
                                theme.surface_hover
                            })
                        })
                        .child(
                            text(mode_label(m, locale))
                                .text_size(px(11.5))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if selected {
                                    theme.fg
                                } else {
                                    theme.fg_secondary
                                }),
                        ),
                );
            }
            body = body.child(mode_track);

            // 2b. Inline Confirm Pill (when an approval-gated action is pending)
            if let Some(confirm) = live.and_then(|l| l.pending_confirm.as_ref()) {
                let req_deny = confirm.request_id.clone();
                let req_allow = confirm.request_id.clone();
                let bridge_deny = bridge.clone();
                let bridge_allow = bridge.clone();
                body = body.child(
                    view()
                        .w_full()
                        .p(px(9.0))
                        .rounded(px(10.0))
                        .bg(with_alpha(theme.danger, 0.08))
                        .border(px(1.0))
                        .border_color(with_alpha(theme.danger, 0.30))
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(confirm.summary.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(confirm.target_app.clone())
                                        .text_size(px(11.0))
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            button()
                                                .on_press(move || {
                                                    bridge_deny.send(
                                                        BotLivePillCommand::ResolveConfirm {
                                                            request_id: req_deny.clone(),
                                                            approved: false,
                                                        },
                                                    );
                                                })
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .bg(theme.surface_elevated)
                                                .border(px(1.0))
                                                .border_color(theme.border)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(locale.tr("Cancel", "取消", "取消"))
                                                        .text_size(px(11.5))
                                                        .text_color(theme.fg_secondary),
                                                ),
                                        )
                                        .child(
                                            button()
                                                .on_press(move || {
                                                    bridge_allow.send(
                                                        BotLivePillCommand::ResolveConfirm {
                                                            request_id: req_allow.clone(),
                                                            approved: true,
                                                        },
                                                    );
                                                })
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .bg(theme.primary)
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    text(locale.tr(
                                                        "Allow",
                                                        "允许操作",
                                                        "允許操作",
                                                    ))
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.primary_fg),
                                                ),
                                        ),
                                ),
                        ),
                );
            }

            // 2c. Inline error banner (if any)
            if let Some(err) = snap.status_error.as_ref().filter(|e| !e.trim().is_empty()) {
                body = body.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(with_alpha(theme.danger, 0.10))
                        .child(
                            text(err.clone())
                                .text_size(px(11.5))
                                .text_color(theme.danger),
                        ),
                );
            }

            // 2c-bis. Demonstrate ("Show me") semantic recording panel
            if let Some(demo) = live.and_then(|l| l.demo_recording.as_ref())
                && (mode == BotLiveCoPilotMode::Demonstrate || !demo.steps.is_empty())
            {
                let step_count = demo.steps.len();
                let replay_running = demo.replay_running;
                let has_steps = step_count > 0;
                let b_clear = bridge.clone();
                let b_replay = bridge.clone();
                let b_save = bridge.clone();

                let mut demo_box = view()
                    .w_full()
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(view().size(px(7.0)).rounded_full().bg(
                                        if replay_running {
                                            pal.accent
                                        } else {
                                            theme.warning
                                        },
                                    ))
                                    .child(
                                        text(demo_status_label(step_count, replay_running, locale))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg),
                                    ),
                            )
                            .child(when(
                                move || has_steps && !replay_running,
                                move || {
                                    let bc = b_clear.clone();
                                    button()
                                        .on_press(move || bc.send(BotLivePillCommand::ClearDemo))
                                        .h(px(20.0))
                                        .px(px(6.0))
                                        .rounded(px(6.0))
                                        .hover(move |s| s.bg(theme.surface_hover))
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            text(locale.tr("Clear", "清空", "清空"))
                                                .text_size(px(10.5))
                                                .text_color(theme.fg_muted),
                                        )
                                },
                            )),
                    );

                if demo.steps.is_empty() {
                    demo_box = demo_box.child(
                        text(locale.tr(
                            "Click or Alt+drag on screen to demonstrate steps.",
                            "在屏幕上点击或按住 Alt 圈选即可录制示范步骤。",
                            "在螢幕上點擊或按住 Alt 圈選即可錄製示範步驟。",
                        ))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                    );
                } else {
                    for step in demo.steps.iter().rev().take(4).rev() {
                        demo_box = demo_box.child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    text(format!("{}.", step.index))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                )
                                .child(
                                    text(step.summary.clone())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_size(px(11.0))
                                        .text_color(if step.redacted {
                                            theme.fg_muted
                                        } else {
                                            theme.fg
                                        })
                                        .truncate(),
                                ),
                        );
                    }

                    if let Some(note) = demo.last_replay_summary.as_deref() {
                        demo_box = demo_box.child(
                            text(note.to_string())
                                .text_size(px(10.5))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        );
                    } else if demo.saved_memory_journal_id.is_some() {
                        demo_box = demo_box.child(
                            text(locale.tr(
                                "Saved to Bot memory",
                                "已保存到 Bot 记忆",
                                "已儲存到 Bot 記憶",
                            ))
                            .text_size(px(10.5))
                            .text_color(theme.success),
                        );
                    }

                    demo_box = demo_box.child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                button()
                                    .on_press(move || {
                                        if !replay_running {
                                            b_save.send(BotLivePillCommand::SaveDemoToMemory);
                                        }
                                    })
                                    .h(px(24.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .bg(theme.surface_card)
                                    .hover(move |s| s.bg(theme.surface_hover))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(locale.tr("Save to memory", "存为记忆", "存為記憶"))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg_secondary),
                                    ),
                            )
                            .child(
                                button()
                                    .on_press(move || {
                                        if !replay_running {
                                            b_replay.send(BotLivePillCommand::ReplayDemo);
                                        }
                                    })
                                    .h(px(24.0))
                                    .px(px(9.0))
                                    .rounded(px(6.0))
                                    .bg(pal.accent)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        text(if replay_running {
                                            locale.tr("Replaying", "回放中", "回放中")
                                        } else {
                                            locale.tr("Replay steps", "回放步骤", "回放步驟")
                                        })
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(contrast_fg(pal.accent)),
                                    ),
                            ),
                    );
                }

                body = body.child(demo_box);
            }

            // 2d. Bounded Live Transcript Strip
            let mut transcript_col = view().w_full().p(px(8.0)).flex_col().gap(px(6.0));
            if snap.transcript.is_empty() {
                transcript_col = transcript_col.child(
                    text(locale.tr(
                        "Speak naturally or type below to work together on screen.",
                        "直接说话或在下方输入指令，我会看着屏幕和你一起操作。",
                        "直接說話或在下方輸入指令，我會看著螢幕和你一起操作。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                );
            } else {
                for line in snap.transcript.iter().rev().take(6).rev() {
                    let who = match line.role {
                        BotLiveTranscriptRole::User => locale.tr("You", "你", "你"),
                        BotLiveTranscriptRole::Bot => snap.bot_name.as_str(),
                        BotLiveTranscriptRole::System => locale.tr("System", "系统", "系統"),
                    };
                    let who_color = match line.role {
                        BotLiveTranscriptRole::User => theme.fg_muted,
                        BotLiveTranscriptRole::Bot => pal.accent,
                        BotLiveTranscriptRole::System => theme.warning,
                    };
                    transcript_col = transcript_col.child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                text(who.to_string())
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(who_color),
                            )
                            .child(
                                text(line.text.clone())
                                    .text_size(px(12.0))
                                    .text_color(theme.fg),
                            ),
                    );
                }
            }
            body = body.child(
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .child(transcript_col),
            );

            // 2e. Conditional Linked Background Worker Strip
            if let Some(worker_sid) = live.and_then(|l| l.linked_worker_sessions.last()) {
                let sid_open = worker_sid.clone();
                let bridge_worker = bridge.clone();
                let worker_count = live.map(|l| l.linked_worker_sessions.len()).unwrap_or(1);
                body = body.child(
                    view()
                        .w_full()
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(pal.soft_tint)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr_fmt(
                                "{count} linked worker",
                                "已关联 {count} 个后台 Worker",
                                "已關聯 {count} 個背景 Worker",
                                &[("count", worker_count.to_string())],
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.accent),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    bridge_worker.send(BotLivePillCommand::OpenWorkerSession(
                                        sid_open.clone(),
                                    ));
                                })
                                .h(px(22.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(pal.accent)
                                .items_center()
                                .justify_center()
                                .child(
                                    text(locale.tr("Open workspace", "查看工作区", "檢視工作區"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(contrast_fg(pal.accent)),
                                ),
                        ),
                );
            }

            // 2f. Hybrid Text Composer (usable when muted or typing precise values)
            let current_draft = draft_text.get();
            let can_send = !current_draft.trim().is_empty();
            let bridge_send = bridge.clone();
            let composer = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(9.0))
                        .bg(theme.input_bg)
                        .border(px(1.0))
                        .border_color(theme.composer_border)
                        .child(
                            input()
                                .w_full()
                                .value(current_draft.clone())
                                .placeholder(locale.tr(
                                    "Type an instruction when speaking is inconvenient",
                                    "不便说话时可在此输入指令",
                                    "不便說話時可在此輸入指令",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(pal.accent)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |val: &str| {
                                    draft_text.set(val.to_string());
                                }),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            let msg = draft_text.get_untracked();
                            let trimmed = msg.trim().to_string();
                            if !trimmed.is_empty() {
                                draft_text.set(String::new());
                                bridge_send.send(BotLivePillCommand::SendText(trimmed));
                            }
                        })
                        .h(px(30.0))
                        .px(px(11.0))
                        .rounded(px(8.0))
                        .bg(if can_send {
                            theme.primary
                        } else {
                            theme.surface_subtle
                        })
                        .items_center()
                        .justify_center()
                        .child(
                            text(locale.tr("Send", "发送", "傳送"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if can_send {
                                    theme.primary_fg
                                } else {
                                    theme.fg_muted
                                }),
                        ),
                );
            body = body.child(composer);

            // 2g. Footer Band: capture scope toggle + shortcut hint + quiet destructive End co-pilot
            let bridge_end = bridge.clone();
            let bridge_scope = bridge.clone();
            let next_scope = next_capture_scope(capture_scope);
            let footer = view()
                .w_full()
                .pt(px(2.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            button()
                                .on_press(move || {
                                    bridge_scope
                                        .send(BotLivePillCommand::SetCaptureScope(next_scope));
                                })
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .bg(theme.surface_subtle)
                                .hover(move |s| s.bg(theme.surface_hover))
                                .child(
                                    text(capture_scope_label(capture_scope, locale))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_secondary),
                                ),
                        )
                        .child(
                            text(locale.tr("Esc×2 stop", "Esc×2 急停", "Esc×2 急停"))
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            bridge_end.send(BotLivePillCommand::EndCoPilot);
                        })
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .bg(with_alpha(theme.danger, 0.10))
                        .hover(move |s| s.bg(with_alpha(theme.danger, 0.18)))
                        .items_center()
                        .justify_center()
                        .child(
                            text(locale.tr("End co-pilot", "结束协同", "結束協同"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.danger),
                        ),
                );
            body = body.child(footer);

            container.child(body).into_element()
        }))
}

/// Cycles the live screen capture scope cleanly in footer quick-switch order.
pub fn next_capture_scope(scope: BotLiveCaptureScope) -> BotLiveCaptureScope {
    match scope {
        BotLiveCaptureScope::ActiveWindow => BotLiveCaptureScope::Display,
        BotLiveCaptureScope::Display => BotLiveCaptureScope::VirtualDesktop,
        BotLiveCaptureScope::VirtualDesktop => BotLiveCaptureScope::ActiveWindow,
    }
}

/// Concise localized header label for the `Demonstrate` ("Show me") recording panel.
pub fn demo_status_label(
    step_count: usize,
    replay_running: bool,
    locale: BotSpaceLocale,
) -> String {
    if replay_running {
        return locale
            .tr("Replaying workflow", "正在回放步骤", "正在回放步驟")
            .to_string();
    }
    if step_count == 0 {
        locale
            .tr("Show me · Ready", "看我示范 · 待录制", "看我示範 · 待錄製")
            .to_string()
    } else {
        locale.tr_fmt(
            "Show me · {count} steps",
            "看我示范 · 已录 {count} 步",
            "看我示範 · 已錄 {count} 步",
            &[("count", step_count.to_string())],
        )
    }
}

/// Default Target-Anchored Confirm Pill width (logical px).
pub const CONFIRM_PILL_WIDTH_PX: f64 = 340.0;
/// Default Target-Anchored Confirm Pill height (logical px).
pub const CONFIRM_PILL_HEIGHT_PX: f64 = 112.0;
/// Vertical clearance between the target element and the Confirm Pill.
pub const CONFIRM_PILL_GAP_PX: f64 = 8.0;
/// Viewport margin enforced when clamping the Confirm Pill inside display bounds.
pub const CONFIRM_PILL_MARGIN_PX: f64 = 12.0;

/// Computes clamped desktop coordinates for the Target-Anchored Confirm Pill.
///
/// Placement rules (Surface Spec §5.2):
/// 1. Prefer placing the pill `8 px` below `target`, horizontally centered.
/// 2. If bottom clearance inside `display_work_area` is insufficient, flip
///    `8 px` above `target`.
/// 3. If `target` is absent, anchor near the upper-center of `active_window`
///    (or `display_work_area`).
/// 4. Always clamp strictly inside `display_work_area` (supporting negative
///    multi-monitor coordinates cleanly).
pub fn compute_confirm_pill_bounds(
    target: Option<vibex_core::ComputerRect>,
    active_window: Option<vibex_core::ComputerRect>,
    display_work_area: vibex_core::ComputerRect,
    pill_size: (f64, f64),
) -> vibex_core::ComputerRect {
    let pill_w = pill_size.0.max(1.0);
    let pill_h = pill_size.1.max(1.0);

    let min_x = display_work_area.x + CONFIRM_PILL_MARGIN_PX;
    let max_x = (display_work_area.x + display_work_area.width - pill_w - CONFIRM_PILL_MARGIN_PX)
        .max(min_x);
    let min_y = display_work_area.y + CONFIRM_PILL_MARGIN_PX;
    let max_y = (display_work_area.y + display_work_area.height - pill_h - CONFIRM_PILL_MARGIN_PX)
        .max(min_y);

    let (raw_x, raw_y) = if let Some(t) = target {
        let center_x = t.x + (t.width - pill_w) * 0.5;
        let below_y = t.y + t.height + CONFIRM_PILL_GAP_PX;
        let above_y = t.y - pill_h - CONFIRM_PILL_GAP_PX;
        let fits_below = below_y <= max_y;
        let fits_above = above_y >= min_y;
        let chosen_y = if fits_below {
            below_y
        } else if fits_above {
            above_y
        } else {
            below_y
        };
        (center_x, chosen_y)
    } else if let Some(win) = active_window {
        let center_x = win.x + (win.width - pill_w) * 0.5;
        let upper_y = win.y + 44.0;
        (center_x, upper_y)
    } else {
        let center_x = display_work_area.x + (display_work_area.width - pill_w) * 0.5;
        let upper_y = display_work_area.y + 56.0;
        (center_x, upper_y)
    };

    vibex_core::ComputerRect {
        x: raw_x.clamp(min_x, max_x),
        y: raw_y.clamp(min_y, max_y),
        width: pill_w,
        height: pill_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> vibex_core::ComputerRect {
        vibex_core::ComputerRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn confirm_pill_places_below_flips_above_clamps_multimonitor_and_falls_back() {
        let work = rect(0.0, 0.0, 1920.0, 1080.0);
        let target = rect(500.0, 300.0, 120.0, 36.0);
        let below = compute_confirm_pill_bounds(
            Some(target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(below.y, target.y + target.height + CONFIRM_PILL_GAP_PX);
        assert_eq!(below.x, 500.0 + (120.0 - CONFIRM_PILL_WIDTH_PX) * 0.5);

        let bottom_target = rect(800.0, 1000.0, 140.0, 40.0);
        let flipped = compute_confirm_pill_bounds(
            Some(bottom_target),
            None,
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(
            flipped.y,
            bottom_target.y - CONFIRM_PILL_HEIGHT_PX - CONFIRM_PILL_GAP_PX
        );

        let left_display = rect(-1920.0, 0.0, 1920.0, 1080.0);
        let edge_target = rect(-1915.0, 200.0, 40.0, 30.0);
        let clamped = compute_confirm_pill_bounds(
            Some(edge_target),
            None,
            left_display,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert!(clamped.x >= left_display.x + CONFIRM_PILL_MARGIN_PX);
        assert!(
            clamped.x + clamped.width
                <= left_display.x + left_display.width - CONFIRM_PILL_MARGIN_PX
        );

        let win = rect(200.0, 100.0, 800.0, 600.0);
        let fallback = compute_confirm_pill_bounds(
            None,
            Some(win),
            work,
            (CONFIRM_PILL_WIDTH_PX, CONFIRM_PILL_HEIGHT_PX),
        );
        assert_eq!(fallback.x, 200.0 + (800.0 - CONFIRM_PILL_WIDTH_PX) * 0.5);
        assert_eq!(fallback.y, 144.0);
    }

    #[test]
    fn phase_presentation_covers_all_phases_without_trailing_ellipses() {
        let phases = [
            BotLiveCoPilotPhase::Connecting,
            BotLiveCoPilotPhase::Listening,
            BotLiveCoPilotPhase::Watching,
            BotLiveCoPilotPhase::Acting,
            BotLiveCoPilotPhase::Guide,
            BotLiveCoPilotPhase::AwaitingConfirm,
            BotLiveCoPilotPhase::Paused,
            BotLiveCoPilotPhase::Stopped,
        ];
        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for phase in phases {
                for speaking in [false, true] {
                    let (_, _, _, label) = live_phase_presentation(phase, speaking, locale);
                    assert!(!label.is_empty());
                    assert!(!label.ends_with('…'), "trailing ellipsis in `{label}`");
                    assert!(!label.ends_with("..."), "trailing dots in `{label}`");
                }
            }
            for mode in [
                BotLiveCoPilotMode::Guide,
                BotLiveCoPilotMode::CoOp,
                BotLiveCoPilotMode::Demonstrate,
            ] {
                let label = mode_label(mode, locale);
                assert!(!label.ends_with('…'));
                assert!(!label.ends_with("..."));
            }
        }
    }

    #[test]
    fn pointer_to_gaze_maps_center_and_clamps_corners() {
        let center = pointer_to_gaze((960.0, 540.0), (1920.0, 1080.0));
        assert!(center.x.abs() < 0.001);
        assert!(center.y.abs() < 0.001);

        let bottom_right = pointer_to_gaze((2400.0, 1500.0), (1920.0, 1080.0));
        assert_eq!(bottom_right.x, 1.0);
        assert_eq!(bottom_right.y, 1.0);
    }

    #[test]
    fn pill_snapshot_merges_streaming_deltas_and_caps_transcript_length() {
        let mut snap = BotLivePillSnapshot::default();
        snap.push_transcript(BotLiveTranscriptRole::Bot, "Got ".to_string(), false);
        snap.push_transcript(BotLiveTranscriptRole::Bot, "it".to_string(), false);
        assert_eq!(snap.transcript.len(), 1);
        assert_eq!(snap.transcript[0].text, "Got it");

        snap.push_transcript(BotLiveTranscriptRole::Bot, "Got it now".to_string(), true);
        assert_eq!(snap.transcript.len(), 1);
        assert!(snap.transcript[0].is_final);
        assert_eq!(snap.transcript[0].text, "Got it now");

        for i in 0..40 {
            snap.push_transcript(BotLiveTranscriptRole::User, format!("line {i}"), true);
        }
        assert_eq!(snap.transcript.len(), PILL_MAX_TRANSCRIPT_LINES);
        assert_eq!(snap.transcript.last().unwrap().text, "line 39");
    }

    #[test]
    fn capture_scope_cycles_and_demo_status_copy_has_no_trailing_ellipses() {
        assert_eq!(
            next_capture_scope(BotLiveCaptureScope::ActiveWindow),
            BotLiveCaptureScope::Display
        );
        assert_eq!(
            next_capture_scope(BotLiveCaptureScope::Display),
            BotLiveCaptureScope::VirtualDesktop
        );
        assert_eq!(
            next_capture_scope(BotLiveCaptureScope::VirtualDesktop),
            BotLiveCaptureScope::ActiveWindow
        );

        for locale in [
            BotSpaceLocale::En,
            BotSpaceLocale::ZhCn,
            BotSpaceLocale::ZhTw,
        ] {
            for (count, running) in [(0, false), (3, false), (3, true)] {
                let lbl = demo_status_label(count, running, locale);
                assert!(!lbl.is_empty());
                assert!(!lbl.ends_with('…') && !lbl.ends_with("..."));
            }
        }
    }
}
