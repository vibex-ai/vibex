//! Cross-platform Native Shell (`nsh`) Spatial Media Workbench (`vibex-media-ui`).
//!
//! Implements Vibex's Route B native media surface across Desktop GPUI
//! (`nsh_core::element::native("vibex-media-video")`) and Native Mobile iOS /
//! Android (`nsh_core::element::video(url)`), sharing one concentric
//! floating-island spatial grammar (`vibex-nsh-ui::workbench`), interactive
//! scrubber, 64-bar audio waveform stage, right timestamp-annotation island,
//! and `@path#t=MM:SS` AI context grounding.
//!
//! # Invariants
//! - `#![forbid(unsafe_code)]`
//! - Zero `gpui` / `desktop-runtime` dependencies.
//! - Zero raw hex/rgb literals (strictly `SpatialWorkbenchTheme` semantic tokens).
//! - Persistent player mounting: video/audio host elements never unmount on UI state changes.
//! - Zero trailing ellipses (`…` / `...`) on any command label or tooltip.

#![forbid(unsafe_code)]

mod bridge;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_base::button;
use nsh_core::element::{NativeEvent, VideoInfo, VideoProgress, input, native, video};
use nsh_core::prelude::*;
use serde_json::json;
use vibex_core::{MediaKind, format_media_timestamp};
use vibex_nsh_ui::{
    bottom_sheet_drawer, icons,
    theme::with_alpha,
    workbench::{
        COMPACT_BREAKPOINT, FLOATING_BOTTOM_CLEARANCE, FLOATING_EDGE_INSET, RIGHT_ISLAND_W,
        SpatialWorkbenchTheme, ai_pod_button, bottom_floating_dock_frame, floating_island_frame,
        floating_pod_shell, pod_icon_btn, pod_text_btn, spatial_top_bar, sub_well,
    },
};

pub use crate::bridge::{
    MediaBridge, MediaContentPhase, MediaHostKind, MediaTimestampNote, MediaUiCommand,
    MediaUiSnapshot, NATIVE_MEDIA_COMPONENT_NAME, PLAYBACK_SPEEDS, PtrEqArc, format_human_bytes,
    format_speed_label, format_timecode_pair, next_playback_speed,
};

const SCRUB_SEGMENTS: usize = 48;

/// Root NSH component mounted inside Desktop `CodeWorkbench` media tabs.
#[component]
pub fn MediaWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) =
        vibex_nsh_ui::use_bridge_snapshot::<Arc<MediaUiSnapshot>, MediaUiCommand>();
    mount_media_workbench_tree(bridge, snapshot)
}

/// Mounts the exact same reactive media workbench directly from an explicit
/// [`MediaBridge`] handle (used by Native Mobile screens).
pub fn render_media_workbench_with_bridge(bridge: Arc<MediaBridge>) -> AnyElement {
    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });
    mount_media_workbench_tree(bridge, snapshot).into_element()
}

fn mount_media_workbench_tree(
    bridge: Arc<MediaBridge>,
    snapshot_sig: Signal<Arc<MediaUiSnapshot>>,
) -> AnyElement {
    let initial_host = snapshot_sig.get_untracked().host_kind;
    let player_ref = element_ref();
    let viewport_w = signal(1080.0_f32);

    // Reactive playback state owned directly in NSH for zero-latency scrubbing & controls.
    let paused = signal(true);
    let muted = signal(false);
    let volume = signal(1.0_f32);
    let rate = signal(1.0_f32);
    let repeat = signal(false);
    let current_time = signal(0.0_f64);
    let duration = signal(0.0_f64);
    let buffering = signal(false);
    let decoded_dims = signal(Option::<(u32, u32)>::None);
    let player_error = signal(Option::<(String, String)>::None);
    let note_draft = signal(String::new());
    let last_src = signal(String::new());

    // Seed duration from server container probe and reset transient error when URL changes.
    effect(move || {
        let snap = snapshot_sig.get();
        let next_url = snap.playback_url.clone().unwrap_or_default();
        if next_url != last_src.get_untracked() {
            last_src.set(next_url);
            player_error.set(None);
            current_time.set(0.0);
            paused.set(true);
            buffering.set(false);
        }
        if let Some(doc) = snap.document.as_ref() {
            if let Some(d) = doc.metadata.duration_secs
                && d.is_finite()
                && d > 0.0
                && duration.get_untracked() <= 0.0
            {
                duration.set(d);
            }
            if let (Some(w), Some(h)) = (doc.metadata.width, doc.metadata.height)
                && decoded_dims.get_untracked().is_none()
            {
                decoded_dims.set(Some((w, h)));
            }
        }
    });

    let seek_to: Arc<dyn Fn(f64)> = Arc::new(move |secs: f64| {
        let max_d = duration.get_untracked();
        let target = if max_d > 0.0 {
            secs.clamp(0.0, max_d)
        } else {
            secs.max(0.0)
        };
        current_time.set(target);
        match initial_host {
            MediaHostKind::DesktopNative => {
                player_ref.command("seek", json!({ "seconds": target }));
            }
            MediaHostKind::MobileVideo => {
                player_ref.seek(target);
            }
        }
    });

    // Keyboard shortcuts (Space, Arrows, Mute, Quote, Escape).
    on_key("space", move |_| {
        if player_error.get_untracked().is_none() {
            paused.update(|p| *p = !*p);
        }
    });
    {
        let seek_back = Arc::clone(&seek_to);
        on_key("left", move |_| {
            seek_back(current_time.get_untracked() - 5.0);
        });
    }
    {
        let seek_fwd = Arc::clone(&seek_to);
        on_key("right", move |_| {
            seek_fwd(current_time.get_untracked() + 5.0);
        });
    }
    on_key("up", move |_| {
        let next = (volume.get_untracked() + 0.1).clamp(0.0, 1.0);
        volume.set(next);
        if next > 0.0 {
            muted.set(false);
        }
    });
    on_key("down", move |_| {
        let next = (volume.get_untracked() - 0.1).clamp(0.0, 1.0);
        volume.set(next);
        if next <= 0.001 {
            muted.set(true);
        }
    });
    {
        let b_quote = Arc::clone(&bridge);
        on_key("alt+q", move |_| {
            b_quote.send(MediaUiCommand::QuoteTimestamp {
                start_secs: current_time.get_untracked(),
                end_secs: None,
            });
        });
    }
    {
        let b_esc = Arc::clone(&bridge);
        on_key("escape", move |_| {
            let snap = snapshot_sig.get_untracked();
            if snap.notice.is_some() {
                b_esc.send(MediaUiCommand::DismissNotice);
            } else if (snap.compact_mode || viewport_w.get_untracked() < COMPACT_BREAKPOINT)
                && snap.notes_open
            {
                b_esc.send(MediaUiCommand::ToggleNotes);
            }
        });
    }

    // Persistent native player element (never unmounted on state/overlay updates!).
    let persistent_player: AnyElement = match initial_host {
        MediaHostKind::DesktopNative => native(NATIVE_MEDIA_COMPONENT_NAME)
            .element_ref(&player_ref)
            .size_full()
            .prop("src", move || {
                json!(snapshot_sig.get().playback_url.clone().unwrap_or_default())
            })
            .prop("paused", move || json!(paused.get()))
            .prop("muted", move || json!(muted.get()))
            .prop("volume", move || json!(volume.get()))
            .prop("rate", move || json!(rate.get()))
            .prop("repeat", move || json!(repeat.get()))
            .prop("audioOnly", move || {
                let is_audio = snapshot_sig
                    .get()
                    .document
                    .as_ref()
                    .is_some_and(|d| d.kind == MediaKind::Audio);
                json!(is_audio)
            })
            .on_native_event(move |ev: &NativeEvent| match ev.name.as_ref() {
                "load" => {
                    if let Some(d) = ev.data.get("duration").and_then(|v| v.as_f64())
                        && d.is_finite()
                        && d > 0.0
                    {
                        duration.set(d);
                    }
                    let w = ev.data.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    let h = ev.data.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    if w > 0 && h > 0 {
                        decoded_dims.set(Some((w, h)));
                    }
                    player_error.set(None);
                    buffering.set(false);
                }
                "progress" => {
                    if let Some(t) = ev.data.get("currentTime").and_then(|v| v.as_f64())
                        && t.is_finite()
                    {
                        current_time.set(t.max(0.0));
                    }
                    if let Some(d) = ev.data.get("duration").and_then(|v| v.as_f64())
                        && d.is_finite()
                        && d > 0.0
                    {
                        duration.set(d);
                    }
                }
                "buffer" => {
                    let is_buf = ev
                        .data
                        .get("buffering")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    buffering.set(is_buf);
                }
                "end" => {
                    if !repeat.get_untracked() {
                        paused.set(true);
                    }
                }
                "error" => {
                    let code = ev
                        .data
                        .get("code")
                        .and_then(|v| v.as_str())
                        .unwrap_or("media_playback_error")
                        .to_string();
                    let message = ev
                        .data
                        .get("message")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            snapshot_sig
                                .get_untracked()
                                .locale
                                .tr(
                                    "Unable to play media on this host",
                                    "无法在本机播放该媒体",
                                    "無法在本機播放該媒體",
                                )
                                .to_string()
                        });
                    paused.set(true);
                    buffering.set(false);
                    player_error.set(Some((code, message)));
                }
                _ => {}
            })
            .into_element(),
        MediaHostKind::MobileVideo => {
            video(move || snapshot_sig.get().playback_url.clone().unwrap_or_default())
                .element_ref(&player_ref)
                .size_full()
                .paused(paused)
                .muted(muted)
                .volume(volume)
                .rate(rate)
                .repeat(repeat)
                .controls(false)
                .progress_interval(250.0)
                .on_load(move |info: &VideoInfo| {
                    if info.duration.is_finite() && info.duration > 0.0 {
                        duration.set(f64::from(info.duration));
                    }
                    let w = info.size.width.0.max(0) as u32;
                    let h = info.size.height.0.max(0) as u32;
                    if w > 0 && h > 0 {
                        decoded_dims.set(Some((w, h)));
                    }
                    player_error.set(None);
                    buffering.set(false);
                })
                .on_progress(move |prog: &VideoProgress| {
                    if prog.current_time.is_finite() {
                        current_time.set(f64::from(prog.current_time).max(0.0));
                    }
                    if prog.duration.is_finite() && prog.duration > 0.0 {
                        duration.set(f64::from(prog.duration));
                    }
                })
                .on_buffer(move |is_buf: &bool| {
                    buffering.set(*is_buf);
                })
                .on_end(move || {
                    if !repeat.get_untracked() {
                        paused.set(true);
                    }
                })
                .on_error(move |msg: &str| {
                    paused.set(true);
                    buffering.set(false);
                    player_error.set(Some(("media_playback_error".to_string(), msg.to_string())));
                })
                .into_element()
        }
    };

    let show_video_layer = computed(move || {
        let snap = snapshot_sig.get();
        matches!(snap.phase, MediaContentPhase::Ready)
            && snap.playback_url.as_deref().is_some_and(|u| !u.is_empty())
            && player_error.get().is_none()
            && snap
                .document
                .as_ref()
                .is_none_or(|d| d.kind == MediaKind::Video)
    });

    let keep_audio_host_mounted = computed(move || {
        let snap = snapshot_sig.get();
        matches!(snap.phase, MediaContentPhase::Ready)
            && snap.playback_url.as_deref().is_some_and(|u| !u.is_empty())
            && player_error.get().is_none()
            && snap
                .document
                .as_ref()
                .is_some_and(|d| d.kind == MediaKind::Audio)
    });

    let top_bridge = Arc::clone(&bridge);
    let overlay_bridge = Arc::clone(&bridge);
    let notes_bridge = Arc::clone(&bridge);
    let dock_bridge = Arc::clone(&bridge);
    let seek_stage = Arc::clone(&seek_to);
    let seek_notes = Arc::clone(&seek_to);
    let seek_dock = Arc::clone(&seek_to);

    view()
        .size_full()
        .flex_col()
        .overflow_hidden()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            if w > 0.0 && (viewport_w.get_untracked() - w).abs() > 2.0 {
                viewport_w.set(w);
            }
        })
        .bg(move || {
            let snap = snapshot_sig.get();
            SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode)
                .stage_well_bg
        })
        .child(dynamic(move || {
            let snap = snapshot_sig.get();
            let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
            let theme =
                SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
            render_top_bar(
                &snap,
                compact,
                decoded_dims.get(),
                current_time.get(),
                theme,
                Arc::clone(&top_bridge),
            )
        }))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .relative()
                .overflow_hidden()
                // Persistent native video/audio host layer.
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .style_when(
                            move || !show_video_layer.get() && !keep_audio_host_mounted.get(),
                            |s| s.hidden(),
                        )
                        .style_when(
                            move || keep_audio_host_mounted.get() && !show_video_layer.get(),
                            |s| s.opacity(0.0).w(px(1.0)).h(px(1.0)),
                        )
                        .child(persistent_player),
                )
                // Click-to-toggle play/pause layer for video canvas.
                .child(
                    button()
                        .on_press(move || {
                            if show_video_layer.get_untracked() {
                                paused.update(|p| *p = !*p);
                            }
                        })
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .style_when(move || !show_video_layer.get(), |s| s.hidden()),
                )
                // Audio stage, loading, or honest codec-fallback diagnostic card.
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_stage_overlay(
                        &snap,
                        compact,
                        player_error.get(),
                        paused.get(),
                        buffering.get(),
                        current_time.get(),
                        duration.get(),
                        theme,
                        Arc::clone(&overlay_bridge),
                        Arc::clone(&seek_stage),
                    )
                }))
                // Right Timestamp Notes Island (compact bottom sheet on narrow viewports).
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    if !snap.notes_open {
                        return view().into_element();
                    }
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_notes_island(
                        &snap,
                        compact,
                        current_time.get(),
                        note_draft,
                        theme,
                        Arc::clone(&notes_bridge),
                        Arc::clone(&seek_notes),
                    )
                }))
                // Bottom Floating Transport Capsule.
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    if !matches!(snap.phase, MediaContentPhase::Ready)
                        || player_error.get().is_some()
                    {
                        return view().into_element();
                    }
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_transport_dock(
                        &snap,
                        compact,
                        paused,
                        muted,
                        rate,
                        repeat,
                        current_time.get(),
                        duration.get(),
                        theme,
                        Arc::clone(&dock_bridge),
                        Arc::clone(&seek_dock),
                    )
                })),
        )
        .into_element()
}

fn render_top_bar(
    snap: &MediaUiSnapshot,
    compact: bool,
    dims: Option<(u32, u32)>,
    current_secs: f64,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<MediaBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;

    let mut left = view().flex_row().items_center().gap(px(6.0)).min_w(px(0.0));

    if let Some(doc) = snap.document.as_ref() {
        let kind_icon = match doc.kind {
            MediaKind::Video => icons::film(),
            MediaKind::Audio => icons::music(),
        };
        left = left.child(
            view()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .bg(theme.sub_well_bg)
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .child(svg(kind_icon).size(px(11.5)).text_color(base.primary))
                .child(
                    text(doc.format.label())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_secondary),
                ),
        );

        if !compact {
            let mut spec_parts: Vec<String> = Vec::new();
            if let Some((w, h)) = dims {
                spec_parts.push(format!("{w}×{h}"));
            }
            if let Some(vc) = doc.metadata.video_codec.as_deref() {
                spec_parts.push(vc.to_string());
            }
            if let Some(ac) = doc.metadata.audio_codec.as_deref() {
                spec_parts.push(ac.to_string());
            }
            if doc.kind == MediaKind::Audio
                && let Some(sr) = doc.metadata.sample_rate_hz
            {
                spec_parts.push(format!("{:.1} kHz", sr as f64 / 1000.0));
            }
            spec_parts.push(format_human_bytes(doc.file_size_bytes));
            left = left.child(
                text(spec_parts.join(" · "))
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(base.fg_muted)
                    .truncate(),
            );
        }
    }

    let center = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            text(snap.display_title.clone())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(base.fg_secondary)
                .truncate(),
        );

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    if let Some(notice) = snap.notice.as_ref() {
        let b_dismiss = Arc::clone(&bridge);
        right = right.child(
            button()
                .on_press(move || b_dismiss.send(MediaUiCommand::DismissNotice))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(with_alpha(base.success, 0.14))
                .child(
                    text(notice.clone())
                        .text_size(px(11.0))
                        .text_color(base.success)
                        .truncate(),
                ),
        );
    }

    let notes_label = if snap.notes.is_empty() {
        loc.tr("Notes", "批注", "批註").to_string()
    } else {
        format!("{} ({})", loc.tr("Notes", "批注", "批註"), snap.notes.len())
    };
    let b_notes = Arc::clone(&bridge);
    right = right.child(pod_text_btn(
        notes_label,
        Some(icons::bookmark()),
        snap.notes_open,
        false,
        theme,
        move || b_notes.send(MediaUiCommand::ToggleNotes),
    ));

    if !compact {
        let b_quote = Arc::clone(&bridge);
        right = right.child(pod_text_btn(
            loc.tr("Quote", "引用", "引用"),
            Some(icons::sparkles()),
            false,
            false,
            theme,
            move || {
                b_quote.send(MediaUiCommand::QuoteTimestamp {
                    start_secs: current_secs,
                    end_secs: None,
                })
            },
        ));
    }

    if snap.system_open_available {
        let b_open = Arc::clone(&bridge);
        right = right.child(pod_icon_btn(
            icons::external_link(),
            false,
            false,
            theme,
            move || b_open.send(MediaUiCommand::OpenInSystemApp),
        ));
    }

    spatial_top_bar(left, center, right, theme)
}

#[allow(clippy::too_many_arguments)]
fn render_stage_overlay(
    snap: &MediaUiSnapshot,
    compact: bool,
    player_error: Option<(String, String)>,
    paused: bool,
    buffering: bool,
    current_secs: f64,
    duration_secs: f64,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<MediaBridge>,
    seek_to: Arc<dyn Fn(f64)>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;

    if let MediaContentPhase::Loading = snap.phase {
        return view()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                text(loc.tr(
                    "Preparing media stream",
                    "正在准备媒体流",
                    "正在準備媒體串流",
                ))
                .text_size(px(12.5))
                .text_color(base.fg_muted),
            )
            .into_element();
    }

    let error_pair = match &snap.phase {
        MediaContentPhase::Error { code, message } => Some((code.clone(), message.clone())),
        MediaContentPhase::Ready => player_error,
        MediaContentPhase::Loading => None,
    };

    if let Some((code, message)) = error_pair {
        let b_retry = Arc::clone(&bridge);
        let b_sys = Arc::clone(&bridge);
        let mut actions = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(pod_text_btn(
                loc.tr("Retry", "重试", "重試"),
                Some(icons::refresh()),
                false,
                false,
                theme,
                move || b_retry.send(MediaUiCommand::Reload),
            ));
        if snap.system_open_available {
            actions = actions.child(
                button()
                    .on_press(move || b_sys.send(MediaUiCommand::OpenInSystemApp))
                    .h(px(28.0))
                    .px(px(12.0))
                    .rounded(px(8.0))
                    .bg(base.primary)
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        svg(icons::external_link())
                            .size(px(12.0))
                            .text_color(base.primary_fg),
                    )
                    .child(
                        text(loc.tr("Open in system app", "用系统应用打开", "以系統應用開啟"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.primary_fg),
                    ),
            );
        }

        let codec_line = snap.document.as_ref().map(|doc| {
            let mut parts = vec![doc.format.label().to_string()];
            if let Some(vc) = doc.metadata.video_codec.as_deref() {
                parts.push(vc.to_string());
            }
            if let Some(ac) = doc.metadata.audio_codec.as_deref() {
                parts.push(ac.to_string());
            }
            parts.push(format_human_bytes(doc.file_size_bytes));
            parts.join(" · ")
        });

        let mut card = view()
            .max_w(px(460.0))
            .p(px(20.0))
            .rounded(px(14.0))
            .bg(theme.island_bg)
            .border_1()
            .border_color(theme.island_rim)
            .flex_col()
            .gap(px(10.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg(icons::alert_triangle())
                            .size(px(16.0))
                            .text_color(base.warning),
                    )
                    .child(
                        text(loc.tr(
                            "Native media codec unavailable",
                            "本机媒体解码器不可用",
                            "本機媒體解碼器不可用",
                        ))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg),
                    ),
            )
            .child(
                text(message)
                    .text_size(px(12.0))
                    .text_color(base.fg_secondary),
            );
        if let Some(meta) = codec_line {
            card = card.child(
                text(meta)
                    .text_size(px(11.0))
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg_muted),
            );
        }
        card = card
            .child(
                text(code)
                    .text_size(px(10.5))
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg_muted),
            )
            .child(actions);

        return view()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(card)
            .into_element();
    }

    let Some(doc) = snap.document.as_ref() else {
        return view().into_element();
    };

    // Pure Audio Acoustic Stage with interactive 64-bar amplitude waveform scrubber.
    if doc.kind == MediaKind::Audio {
        let right_pad = if !compact && snap.notes_open {
            RIGHT_ISLAND_W + FLOATING_EDGE_INSET * 2.0
        } else {
            FLOATING_EDGE_INSET * 1.5
        };
        let peaks: Vec<u8> = if !doc.metadata.waveform_peaks.is_empty() {
            doc.metadata.waveform_peaks.clone()
        } else {
            (0..64)
                .map(|i| {
                    let phase =
                        (i as f32 * 0.42).sin().abs() * 0.65 + (i as f32 * 0.17).cos().abs() * 0.35;
                    ((phase * 78.0) as u8).clamp(12, 92)
                })
                .collect()
        };
        let progress_ratio = if duration_secs > 0.01 {
            (current_secs / duration_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bar_count = peaks.len().max(1);

        let mut waveform = view()
            .w_full()
            .h(px(96.0))
            .px(px(6.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(2.0));

        for (idx, amp) in peaks.into_iter().enumerate() {
            let frac = (idx as f64 + 0.5) / bar_count as f64;
            let played = frac <= progress_ratio;
            let h_px = (f32::from(amp.max(8)) * 0.84).clamp(8.0, 84.0);
            let seek_bar = Arc::clone(&seek_to);
            waveform = waveform.child(
                button()
                    .on_press(move || {
                        if duration_secs > 0.0 {
                            seek_bar(frac * duration_secs);
                        }
                    })
                    .flex_1()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(
                        view()
                            .w(px(3.0))
                            .h(px(h_px))
                            .rounded(px(2.0))
                            .bg(if played {
                                base.primary
                            } else {
                                with_alpha(base.fg_muted, 0.34)
                            }),
                    ),
            );
        }

        let mut specs: Vec<String> = Vec::new();
        if let Some(ac) = doc.metadata.audio_codec.as_deref() {
            specs.push(ac.to_string());
        }
        if let Some(sr) = doc.metadata.sample_rate_hz {
            specs.push(format!("{:.1} kHz", sr as f64 / 1000.0));
        }
        if let Some(ch) = doc.metadata.channels {
            specs.push(match ch {
                1 => loc.tr("Mono", "单声道", "單聲道").to_string(),
                2 => loc.tr("Stereo", "立体声", "立體聲").to_string(),
                n => loc.tr_fmt(
                    "{count} ch",
                    "{count} 声道",
                    "{count} 聲道",
                    &[("count", n.to_string())],
                ),
            });
        }
        if let Some(br) = doc.metadata.bitrate_kbps {
            specs.push(format!("{br} kbps"));
        }

        return view()
            .size_full()
            .pl(px(FLOATING_EDGE_INSET * 1.5))
            .pr(px(right_pad))
            .pb(px(FLOATING_BOTTOM_CLEARANCE))
            .items_center()
            .justify_center()
            .child(
                view()
                    .w_full()
                    .max_w(px(620.0))
                    .p(px(24.0))
                    .rounded(px(16.0))
                    .bg(theme.island_bg)
                    .border_1()
                    .border_color(theme.island_rim)
                    .shadow_lg()
                    .flex_col()
                    .gap(px(16.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                view()
                                    .size(px(44.0))
                                    .rounded(px(12.0))
                                    .bg(theme.ai_pill_bg)
                                    .border_1()
                                    .border_color(theme.ai_pill_border)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        svg(icons::music()).size(px(20.0)).text_color(base.primary),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        text(doc.title.clone())
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(base.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        text(specs.join(" · "))
                                            .text_size(px(11.5))
                                            .tabular_nums()
                                            .text_color(base.fg_muted),
                                    ),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .rounded(px(12.0))
                            .bg(theme.sub_well_bg)
                            .px(px(10.0))
                            .py(px(8.0))
                            .child(waveform),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text(format_media_timestamp(current_secs))
                                    .text_size(px(11.0))
                                    .tabular_nums()
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(base.fg_secondary),
                            )
                            .child(
                                text(if paused {
                                    loc.tr("Paused", "已暂停", "已暫停")
                                } else if buffering {
                                    loc.tr("Buffering", "缓冲中", "緩衝中")
                                } else {
                                    loc.tr("Playing", "正在播放", "正在播放")
                                })
                                .text_size(px(11.0))
                                .text_color(base.fg_muted),
                            )
                            .child(
                                text(format_media_timestamp(duration_secs))
                                    .text_size(px(11.0))
                                    .tabular_nums()
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(base.fg_secondary),
                            ),
                    ),
            )
            .into_element();
    }

    // Subtle buffering pill over active video canvas.
    if buffering {
        return view()
            .absolute()
            .top(px(FLOATING_EDGE_INSET))
            .left(px(FLOATING_EDGE_INSET))
            .pointer_events(PointerEvents::None)
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(9.0))
            .bg(theme.island_bg)
            .border_1()
            .border_color(theme.island_rim)
            .child(
                text(loc.tr("Buffering", "缓冲中", "緩衝中"))
                    .text_size(px(11.0))
                    .text_color(base.fg_secondary),
            )
            .into_element();
    }

    view().into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_notes_island(
    snap: &MediaUiSnapshot,
    compact: bool,
    current_secs: f64,
    note_draft: Signal<String>,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<MediaBridge>,
    seek_to: Arc<dyn Fn(f64)>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let title = loc.tr("Timestamp notes", "时间点批注", "時間點批註");

    let b_add = Arc::clone(&bridge);
    let draft_val = note_draft.get();
    let pin_time_label = format_media_timestamp(current_secs);
    let composer = view()
        .w_full()
        .p(px(8.0))
        .border_b_1()
        .border_color(base.divider_border)
        .flex_col()
        .gap(px(6.0))
        .child(
            input()
                .value(draft_val)
                .placeholder(loc.tr(
                    "Note at current time",
                    "在当前时间点记录批注",
                    "在目前時間點記錄批註",
                ))
                .w_full()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(base.input_bg)
                .border_1()
                .border_color(base.input_border)
                .text_size(px(11.5))
                .text_color(base.fg)
                .on_change(move |val: &str| note_draft.set(val.to_string())),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(format!("@{pin_time_label}"))
                        .text_size(px(10.5))
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary),
                )
                .child(pod_text_btn(
                    loc.tr("Pin note", "添加批注", "新增批註"),
                    Some(icons::plus()),
                    false,
                    false,
                    theme,
                    move || {
                        let txt = note_draft.get_untracked();
                        b_add.send(MediaUiCommand::AddNote {
                            start_secs: current_secs,
                            text: txt,
                        });
                        note_draft.set(String::new());
                    },
                )),
        );

    let mut list = view().w_full().p(px(8.0)).flex_col().gap(px(6.0));
    if snap.notes.is_empty() {
        list = list.child(
            view().w_full().py(px(18.0)).items_center().child(
                text(loc.tr(
                    "Pin notes along the timeline and dispatch them to chat",
                    "在时间轴添加批注，一键发送到对话",
                    "在時間軸新增批註，一鍵傳送到對話",
                ))
                .text_size(px(11.5))
                .text_color(base.fg_muted),
            ),
        );
    } else {
        for note in &snap.notes {
            let start = note.start_secs;
            let id = note.id;
            let seek_note = Arc::clone(&seek_to);
            let b_del = Arc::clone(&bridge);
            let b_quote_note = Arc::clone(&bridge);
            list = list.child(
                view()
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(9.0))
                    .bg(theme.sub_well_bg)
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                button()
                                    .on_press(move || seek_note(start))
                                    .h(px(20.0))
                                    .px(px(6.0))
                                    .rounded(px(5.0))
                                    .bg(theme.ai_pill_bg)
                                    .child(
                                        text(format_media_timestamp(start))
                                            .text_size(px(10.5))
                                            .tabular_nums()
                                            .font_family(SharedString::from("monospace"))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(base.primary),
                                    ),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(pod_icon_btn(
                                        icons::sparkles(),
                                        false,
                                        false,
                                        theme,
                                        move || {
                                            b_quote_note.send(MediaUiCommand::QuoteTimestamp {
                                                start_secs: start,
                                                end_secs: None,
                                            });
                                        },
                                    ))
                                    .child(pod_icon_btn(
                                        icons::trash(),
                                        false,
                                        false,
                                        theme,
                                        move || b_del.send(MediaUiCommand::RemoveNote { id }),
                                    )),
                            ),
                    )
                    .child(
                        text(if note.text.trim().is_empty() {
                            loc.tr("Timestamp marker", "时间点标记", "時間點標記")
                                .to_string()
                        } else {
                            note.text.clone()
                        })
                        .text_size(px(11.5))
                        .text_color(base.fg),
                    ),
            );
        }
    }

    let mut body = view().w_full().flex_col().child(composer).child(list);
    if !snap.notes.is_empty() {
        let b_dispatch = Arc::clone(&bridge);
        body = body.child(
            view().w_full().p(px(8.0)).child(
                button()
                    .on_press(move || b_dispatch.send(MediaUiCommand::DispatchNotesToChat))
                    .w_full()
                    .h(px(30.0))
                    .rounded(px(8.0))
                    .bg(base.primary)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .child(
                        svg(icons::sparkles())
                            .size(px(12.0))
                            .text_color(base.primary_fg),
                    )
                    .child(
                        text(loc.tr("Dispatch to chat", "发送到对话", "傳送到對話"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.primary_fg),
                    ),
            ),
        );
    }

    let b_close = Arc::clone(&bridge);
    if compact {
        return bottom_sheet_drawer(
            title,
            None,
            380.0,
            scroll().max_h(px(300.0)).child(body).into_element(),
            None,
            base,
            move || b_close.send(MediaUiCommand::ToggleNotes),
        );
    }

    floating_island_frame(false, RIGHT_ISLAND_W, title, body, theme, move || {
        b_close.send(MediaUiCommand::ToggleNotes)
    })
}

#[allow(clippy::too_many_arguments)]
fn render_transport_dock(
    snap: &MediaUiSnapshot,
    compact: bool,
    paused: Signal<bool>,
    muted: Signal<bool>,
    rate: Signal<f32>,
    repeat: Signal<bool>,
    current_secs: f64,
    duration_secs: f64,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<MediaBridge>,
    seek_to: Arc<dyn Fn(f64)>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let is_paused = paused.get();
    let is_muted = muted.get();
    let cur_rate = rate.get();
    let is_repeat = repeat.get();

    // Interactive segmented timeline scrub bar.
    let ratio = if duration_secs > 0.01 {
        (current_secs / duration_secs).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut scrub_track = view()
        .w(px(if compact { 120.0 } else { 220.0 }))
        .h(px(24.0))
        .px(px(4.0))
        .flex_row()
        .items_center()
        .gap(px(1.0));
    for idx in 0..SCRUB_SEGMENTS {
        let frac = (idx as f64 + 0.5) / SCRUB_SEGMENTS as f64;
        let filled = frac <= ratio;
        let has_note = duration_secs > 0.1
            && snap.notes.iter().any(|n| {
                let nf = (n.start_secs / duration_secs).clamp(0.0, 1.0);
                (nf - frac).abs() < (0.6 / SCRUB_SEGMENTS as f64)
            });
        let seek_seg = Arc::clone(&seek_to);
        scrub_track = scrub_track.child(
            button()
                .on_press(move || {
                    if duration_secs > 0.0 {
                        seek_seg(frac * duration_secs);
                    }
                })
                .flex_1()
                .h_full()
                .flex_row()
                .items_center()
                .child(
                    view()
                        .w_full()
                        .h(px(if has_note { 8.0 } else { 4.0 }))
                        .rounded(px(2.0))
                        .bg(if has_note {
                            base.warning
                        } else if filled {
                            base.primary
                        } else {
                            with_alpha(base.fg_muted, 0.28)
                        }),
                ),
        );
    }

    let left = if compact {
        view().into_element()
    } else {
        floating_pod_shell(theme)
            .child(
                view().px(px(8.0)).child(
                    text(format_timecode_pair(current_secs, duration_secs))
                        .text_size(px(11.0))
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_secondary),
                ),
            )
            .into_element()
    };

    let seek_back = Arc::clone(&seek_to);
    let seek_fwd = Arc::clone(&seek_to);
    let mut center_well = sub_well(theme)
        .child(pod_icon_btn(
            if is_paused {
                icons::play()
            } else {
                icons::pause()
            },
            !is_paused,
            false,
            theme,
            move || paused.update(|p| *p = !*p),
        ))
        .child(pod_icon_btn(
            icons::chevron_left(),
            false,
            false,
            theme,
            move || seek_back(current_secs - 5.0),
        ))
        .child(scrub_track)
        .child(pod_icon_btn(
            icons::chevron_right(),
            false,
            false,
            theme,
            move || seek_fwd(current_secs + 5.0),
        ))
        .child(pod_icon_btn(
            if is_muted {
                icons::volume_x()
            } else {
                icons::volume_2()
            },
            is_muted,
            false,
            theme,
            move || muted.update(|m| *m = !*m),
        ));

    if !compact {
        center_well = center_well
            .child(pod_text_btn(
                format_speed_label(cur_rate),
                None,
                (cur_rate - 1.0).abs() > 0.05,
                false,
                theme,
                move || rate.set(next_playback_speed(cur_rate)),
            ))
            .child(pod_icon_btn(
                icons::repeat(),
                is_repeat,
                false,
                theme,
                move || repeat.update(|r| *r = !*r),
            ));
    }

    let b_quote = Arc::clone(&bridge);
    let center = floating_pod_shell(theme)
        .child(center_well)
        .child(ai_pod_button(
            loc.tr("Quote", "引用", "引用"),
            false,
            theme,
            move || {
                b_quote.send(MediaUiCommand::QuoteTimestamp {
                    start_secs: current_secs,
                    end_secs: None,
                })
            },
        ));

    let right = if compact {
        floating_pod_shell(theme)
            .child(
                view().px(px(6.0)).child(
                    text(format_media_timestamp(current_secs))
                        .text_size(px(10.5))
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_secondary),
                ),
            )
            .into_element()
    } else {
        let b_pin = Arc::clone(&bridge);
        floating_pod_shell(theme)
            .child(sub_well(theme).child(pod_text_btn(
                loc.tr("Pin", "标记", "標記"),
                Some(icons::bookmark()),
                false,
                false,
                theme,
                move || {
                    b_pin.send(MediaUiCommand::AddNote {
                        start_secs: current_secs,
                        text: String::new(),
                    });
                },
            )))
            .into_element()
    };

    bottom_floating_dock_frame(left, center, right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_cycle_and_timecode_formatting_are_stable() {
        assert_eq!(next_playback_speed(1.0), 1.25);
        assert_eq!(next_playback_speed(2.0), 0.5);
        assert_eq!(format_speed_label(1.0), "1x");
        assert_eq!(format_speed_label(1.25), "1.25x");
        assert_eq!(format_timecode_pair(65.0, 3600.0), "01:05 / 01:00:00");
    }
}
