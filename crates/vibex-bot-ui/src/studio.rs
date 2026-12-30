//! Full-canvas Bot Adoption Studio, MEMORY.md / SOUL.md / Topic Note Editor,
//! Workspace File Preview modal, and Idle Bots Cleanup modal in NSH.

use std::{sync::Arc, time::Instant};

use nsh_base::{button, input, text_view};
use nsh_core::{
    canvas::LineCap,
    element::{PointerEvents, ResponderEvent, TouchClaim},
    prelude::*,
};
use vibex_core::{
    BotAutonomyPreset, BotAvatarColor, BotId, BotRemoteGrantKind, BotReplyStyle, BotSilhouetteSpec,
    ProjectId, REMOTE_CAPABILITY_PEER_FEDERATION_V1, SessionRuntimeSelection,
};
use vibex_ui::bot_avatar::{
    AvatarMood, AvatarMotionState, AvatarRenderPalette, DEFAULT_AVATAR_DEPTH, compute_pose,
    gallery_presets, get_or_build_volume, hash_seed, project_frame, resolve_bot_silhouette,
};

use crate::{
    avatar::{AvatarLiveClock, claim_avatar_orbit_drag, paint_avatar_frame_into, with_orbit_state},
    bridge::{
        BotCreateRemoteGrantDraft, BotCreatingSnapshot, BotDocEditorSnapshot, BotDocTarget,
        BotFilePreviewSnapshot, BotSpaceAppearance, BotSpaceBridge, BotSpaceCommand,
        BotSpaceLocale, BotSpaceSnapshot,
    },
    carousel::{AvatarCarouselSignals, bot_adoption_stage, preset_label},
    color_picker::{ColorPickerSignals, rainbow_color_trigger, render_color_picker_panel},
    controls::{
        badge_pill, format_bytes, gradient_button, icon_btn, pill_button, preset_bot_bio,
        toggle_switch,
    },
    icons,
    inspector::styled_input,
    runtime_picker::{
        BotRuntimePickerSignals, render_brand_icon, render_runtime_popover_card,
        resolve_effective_selection, resolve_runtime_summary_icon, summarize_runtime,
    },
    theme::{
        ALL_AVATAR_COLORS, SpaceTheme, autonomy_label, bot_palette, reply_style_label, with_alpha,
    },
};

/// Single shared progressive-disclosure tray below the quiet preference bar
/// (or anchored below the color row for `ColorPicker`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptionTray {
    ColorPicker,
    Runtime,
    ReplyStyle,
    Autonomy,
    Projects,
    RemoteInstances,
}

#[derive(Clone, Copy)]
pub struct BotCreateSignals {
    pub name: Signal<String>,
    pub name_focused: Signal<bool>,
    pub description: Signal<String>,
    pub desc_focused: Signal<bool>,
    /// `None` = Phase 0 browsing parade; `Some(idx)` = Phase 1 adoption sheet.
    pub selected_preset_idx: Signal<Option<usize>>,
    pub custom_silhouette: Signal<Option<BotSilhouetteSpec>>,
    pub preview_motion: Signal<AvatarMotionState>,
    pub color: Signal<BotAvatarColor>,
    pub color_picker: ColorPickerSignals,
    pub reply_style: Signal<BotReplyStyle>,
    pub autonomy: Signal<BotAutonomyPreset>,
    pub delegate_code: Signal<bool>,
    pub allowed_projects: Signal<Vec<ProjectId>>,
    pub remote_grants: Signal<Vec<BotCreateRemoteGrantDraft>>,
    pub default_runtime: Signal<Option<SessionRuntimeSelection>>,
    pub runtime_picker: BotRuntimePickerSignals,
    pub open_tray: Signal<Option<AdoptionTray>>,
    pub pet_whisper: Signal<Option<String>>,
    pub name_shuffle_step: Signal<usize>,
    pub pet_step: Signal<usize>,
    pub carousel: AvatarCarouselSignals,
}

impl BotCreateSignals {
    pub fn new() -> Self {
        let initial_color = gallery_presets()
            .into_iter()
            .next()
            .map(|p| p.default_color)
            .unwrap_or(BotAvatarColor::Coral);
        Self {
            name: signal(String::new()),
            name_focused: signal(false),
            description: signal(String::new()),
            desc_focused: signal(false),
            selected_preset_idx: signal(None),
            custom_silhouette: signal(None),
            preview_motion: signal(AvatarMotionState::Idle),
            color: signal(initial_color),
            color_picker: ColorPickerSignals::new(),
            reply_style: signal(BotReplyStyle::WarmDetailed),
            autonomy: signal(BotAutonomyPreset::StandardEngineering),
            delegate_code: signal(true),
            allowed_projects: signal(Vec::new()),
            remote_grants: signal(Vec::new()),
            default_runtime: signal(None),
            runtime_picker: BotRuntimePickerSignals::new(),
            open_tray: signal(None),
            pet_whisper: signal(None),
            name_shuffle_step: signal(0),
            pet_step: signal(0),
            carousel: AvatarCarouselSignals::new(),
        }
    }

    pub fn reset(&self) {
        let initial_color = gallery_presets()
            .into_iter()
            .next()
            .map(|p| p.default_color)
            .unwrap_or(BotAvatarColor::Coral);
        self.name.set(String::new());
        self.name_focused.set(false);
        self.description.set(String::new());
        self.desc_focused.set(false);
        self.selected_preset_idx.set(None);
        self.custom_silhouette.set(None);
        self.preview_motion.set(AvatarMotionState::Idle);
        self.color.set(initial_color);
        self.color_picker.reset();
        self.reply_style.set(BotReplyStyle::WarmDetailed);
        self.autonomy.set(BotAutonomyPreset::StandardEngineering);
        self.delegate_code.set(true);
        self.allowed_projects.set(Vec::new());
        self.remote_grants.set(Vec::new());
        self.default_runtime.set(None);
        self.runtime_picker.reset();
        self.open_tray.set(None);
        self.pet_whisper.set(None);
        self.name_shuffle_step.set(0);
        self.pet_step.set(0);
        self.carousel.reset();
    }
}

impl Default for BotCreateSignals {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
pub struct BotDocEditorSignals {
    pub synced_key: Signal<Option<String>>,
    pub title: Signal<String>,
    pub content: Signal<String>,
    pub edit_mode: Signal<bool>,
    pub last_read_tap: Stored<Option<Instant>>,
}

impl BotDocEditorSignals {
    pub fn new() -> Self {
        Self {
            synced_key: signal(None),
            title: signal(String::new()),
            content: signal(String::new()),
            edit_mode: signal(false),
            last_read_tap: stored(None),
        }
    }

    pub fn sync_from(&self, doc: &BotDocEditorSnapshot) {
        let key = format!("{}:{:?}:{}", doc.bot_id.as_str(), doc.target, doc.title);
        if self.synced_key.get().as_deref() != Some(key.as_str()) {
            self.synced_key.set(Some(key));
            self.title.set(doc.title.clone());
            self.content.set(doc.content.clone());
            self.edit_mode
                .set(matches!(doc.target, BotDocTarget::NewTopic));
            self.last_read_tap.with(|slot| *slot = None);
        }
    }
}

impl Default for BotDocEditorSignals {
    fn default() -> Self {
        Self::new()
    }
}

const PREVIEW_MOTION_CYCLE: [AvatarMotionState; 5] = [
    AvatarMotionState::Idle,
    AvatarMotionState::Thinking,
    AvatarMotionState::Working,
    AvatarMotionState::Waiting,
    AvatarMotionState::Done,
];

fn preview_motion_label(state: AvatarMotionState, locale: BotSpaceLocale) -> &'static str {
    match state {
        AvatarMotionState::Idle => locale.tr("Idle", "待机", "待機"),
        AvatarMotionState::Thinking => locale.tr("Thinking", "思考中", "思考中"),
        AvatarMotionState::Working => locale.tr("Working", "工作中", "工作中"),
        AvatarMotionState::Waiting => locale.tr("Waiting", "等待中", "等待中"),
        AvatarMotionState::Done => locale.tr("Done", "完成", "完成"),
        AvatarMotionState::Blocked => locale.tr("Needs you", "待确认", "待確認"),
        AvatarMotionState::Paused => locale.tr("Paused", "已暂停", "已暫停"),
    }
}

fn next_preview_motion(cur: AvatarMotionState) -> AvatarMotionState {
    let idx = PREVIEW_MOTION_CYCLE
        .iter()
        .position(|&s| s == cur)
        .unwrap_or(0);
    PREVIEW_MOTION_CYCLE[(idx + 1) % PREVIEW_MOTION_CYCLE.len()]
}

fn pet_reaction_text(step: usize, locale: BotSpaceLocale) -> &'static str {
    let lines: [&str; 4] = match locale {
        BotSpaceLocale::En => [
            "Happy to meet you!",
            "Ready whenever you are.",
            "Thanks for the pat!",
            "Let's build something cool.",
        ],
        BotSpaceLocale::ZhCn => [
            "摸头收到，很开心认识你",
            "随时准备出发",
            "这个名字听起来不错",
            "一起把事情做好吧",
        ],
        BotSpaceLocale::ZhTw => [
            "摸頭收到，很開心認識你",
            "隨時準備出發",
            "這個名字聽起來不錯",
            "一起把事情做好吧",
        ],
        BotSpaceLocale::Ja => [
            "はじめまして！よろしくね",
            "いつでも出発できますよ",
            "なでてくれてありがとう！",
            "一緒にいいものを作ろうね",
        ],
        BotSpaceLocale::Ko => [
            "만나서 반가워요!",
            "언제든 준비돼 있어요.",
            "쓰다듬어 줘서 고마워요!",
            "함께 멋진 걸 만들어 봐요.",
        ],
        BotSpaceLocale::De => [
            "Schön, dich kennenzulernen!",
            "Bereit, wann immer du es bist.",
            "Danke fürs Streicheln!",
            "Lass uns etwas Tolles bauen.",
        ],
        BotSpaceLocale::Fr => [
            "Ravi de te rencontrer !",
            "Prêt quand tu veux.",
            "Merci pour la caresse !",
            "Construisons quelque chose de super.",
        ],
        BotSpaceLocale::Es => [
            "¡Encantado de conocerte!",
            "Listo cuando tú quieras.",
            "¡Gracias por la caricia!",
            "Construyamos algo genial.",
        ],
        BotSpaceLocale::PtBr => [
            "Prazer em conhecer você!",
            "Pronto quando você estiver.",
            "Obrigado pelo carinho!",
            "Vamos construir algo incrível.",
        ],
        BotSpaceLocale::Ru => [
            "Рад знакомству!",
            "Готов, когда скажешь.",
            "Спасибо за поглаживание!",
            "Давай сделаем что-то классное.",
        ],
    };
    lines[step % lines.len()]
}

/// Minimal monochrome ghost chip used for topbar actions and inline preference triggers.
fn quiet_chip(
    label: impl Into<String>,
    dot_color: Option<Hsla>,
    icon: Option<nsh_core::element::ImageSrc>,
    active: bool,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let label_str = label.into();
    let bg = if active {
        theme.surface_active
    } else {
        theme.surface_subtle
    };
    let fg = if active { theme.fg } else { theme.fg_secondary };

    let mut btn = button()
        .on_press(on_press)
        .h(px(28.0))
        .px(px(11.0))
        .rounded_full()
        .bg(bg)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .transition_all()
        .duration(140.0)
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.scale(0.96));

    if let Some(col) = dot_color {
        btn = btn.child(view().size(px(7.0)).rounded_full().bg(col));
    }
    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(12.0)).text_color(theme.fg_muted));
    }

    btn.child(
        text(label_str)
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg),
    )
}

/// Renders the full-canvas Grok Bot–inspired two-phase Bot Adoption Studio.
///
/// Serves both `BotSpaceViewTarget::CreateBot` (`can_close = has_existing_bots`)
/// and the initial empty state when the user has not adopted any Bot yet
/// (`can_close = false`).
pub fn render_create_bot_studio(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotCreateSignals,
    avatar_clock: AvatarLiveClock,
    can_close: bool,
) -> impl IntoElement {
    let locale = snap.locale;
    let presets = Arc::new(gallery_presets());
    let preset_count = presets.len();

    let cur_selected_idx = sig.selected_preset_idx.get();
    let cur_custom = sig.custom_silhouette.get();
    let cur_preview_motion = sig.preview_motion.get();
    let cur_color = sig.color.get();
    let cur_reply = sig.reply_style.get();
    let cur_autonomy = sig.autonomy.get();
    let cur_delegate = sig.delegate_code.get();
    let cur_projects = sig.allowed_projects.get();
    let cur_remote_grants = sig.remote_grants.get();
    let cur_tray = sig.open_tray.get();
    let cur_pet_whisper = sig.pet_whisper.get();

    let selected_preset = cur_selected_idx.and_then(|i| presets.get(i).cloned());
    let pal = bot_palette(cur_color, theme.dark);

    const TOPBAR_H: f32 = 52.0;
    const STAGE_TOP_PAD: f32 = 24.0;
    let stage_y_offset = TOPBAR_H + STAGE_TOP_PAD;

    let b_close = bridge.clone();
    let b_create = bridge.clone();

    // Topbar: ultra-quiet monochrome header, zero card chrome.
    let mut topbar_right = view().flex_row().items_center().gap(px(8.0));
    if cur_selected_idx.is_some() {
        let motion_label = format!(
            "{} · {}",
            locale.tr("Preview", "试看状态", "試看狀態"),
            preview_motion_label(cur_preview_motion, locale)
        );
        topbar_right = topbar_right.child(quiet_chip(
            motion_label,
            None,
            Some(icons::eye()),
            cur_preview_motion != AvatarMotionState::Idle,
            theme,
            move || {
                let next = next_preview_motion(sig.preview_motion.with_untracked(|v| *v));
                sig.preview_motion.set(next);
            },
        ));
    }
    if can_close {
        topbar_right = topbar_right.child(icon_btn(
            icons::x_mark(),
            28.0,
            14.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || b_close.send(BotSpaceCommand::CloseSubView),
        ));
    }

    let topbar_title = if can_close {
        locale.tr("New Bot", "新建 Bot", "新建 Bot")
    } else {
        locale.tr("Vibex Bots", "领养你的第一个 Bot", "領養你的第一個 Bot")
    };

    let topbar = view()
        .w_full()
        .h(px(TOPBAR_H))
        .px(px(22.0))
        .flex_row()
        .items_center()
        .justify_between()
        .on_press(|| {})
        .child(
            text(topbar_title)
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .child(topbar_right);

    // Centered top parade & spring-centering stage
    let stage = bot_adoption_stage(
        cur_selected_idx,
        cur_color,
        cur_custom.clone(),
        cur_preview_motion,
        cur_pet_whisper,
        locale,
        theme,
        avatar_clock,
        sig.carousel,
        move |idx, preset| {
            sig.selected_preset_idx.set(Some(idx));
            sig.custom_silhouette.set(Some(preset.spec.clone()));
            sig.color.set(preset.default_color);
            sig.pet_whisper.set(None);
            sig.preview_motion.set(AvatarMotionState::Idle);
        },
        move |_idx, _preset| {
            let next_step = sig.pet_step.with_untracked(|v| v.wrapping_add(1));
            sig.pet_step.set(next_step);
            sig.pet_whisper
                .set(Some(pet_reaction_text(next_step, locale).to_string()));
        },
        move || {
            sig.selected_preset_idx.set(None);
            sig.open_tray.set(None);
            sig.pet_whisper.set(None);
            sig.preview_motion.set(AvatarMotionState::Idle);
        },
    );

    // Effective draft runtime selection (explicit override -> desktop default -> catalog fallback)
    let cur_runtime = sig
        .default_runtime
        .get()
        .or_else(|| snap.default_new_bot_runtime.clone());
    let resolved_runtime =
        resolve_effective_selection(snap.runtime_catalog.as_deref(), cur_runtime.as_ref());

    // Lower body: Phase 0 (Browsing invitation) vs Phase 1 (Minimalist Adoption Sheet)
    let lower_content = if let Some(active_preset) = selected_preset {
        let fallback_name = preset_label(&active_preset, locale).to_string();

        // Sample names for quick shuffle
        let sample_names: &'static [&'static str] = match locale {
            BotSpaceLocale::ZhCn | BotSpaceLocale::ZhTw => active_preset.sample_names_zh,
            _ => active_preset.sample_names_en,
        };

        // Borderless centered large name input with hairline underline & shuffle button.
        // We render a true centered overlay placeholder that disappears immediately on focus
        // so the blinking caret never appears parked after left-aligned placeholder text.
        let name_placeholder_slot = dynamic(move || {
            if sig.name.get().is_empty() && !sig.name_focused.get() {
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .pointer_events(PointerEvents::None)
                    .child(
                        text(locale.tr("Name your companion", "给它起个名字", "幫它取個名字"))
                            .text_size(px(24.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(with_alpha(theme.fg_muted, 0.72)),
                    )
                    .into_element()
            } else {
                view().size(px(0.0)).into_element()
            }
        });
        let name_input_wrap = view()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(34.0))
            .justify_center()
            .child(
                input()
                    .w_full()
                    .value(move || sig.name.get())
                    .caret_color(theme.fg)
                    .text_size(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .text_center()
                    .on_focus(move || sig.name_focused.set(true))
                    .on_blur(move || sig.name_focused.set(false))
                    .on_change(move |v: &str| {
                        sig.name.set(v.to_string());
                        sig.pet_whisper.set(None);
                        sig.carousel.trigger_nod(avatar_clock.peek_time_secs());
                    }),
            )
            .child(name_placeholder_slot);

        let name_row = view()
            .w_full()
            .max_w(px(360.0))
            .pb(px(6.0))
            .border_b_1()
            .border_color(move || {
                if sig.name_focused.get() || !sig.name.get().trim().is_empty() {
                    theme.border_strong
                } else {
                    theme.border
                }
            })
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(view().w(px(28.0))) // optical symmetry balance for shuffle button on right
            .child(name_input_wrap)
            .child(icon_btn(
                icons::refresh_cw(),
                28.0,
                14.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || {
                    if !sample_names.is_empty() {
                        let step = sig.name_shuffle_step.with_untracked(|v| *v);
                        let picked = sample_names[step % sample_names.len()];
                        sig.name_shuffle_step.set(step.wrapping_add(1));
                        sig.name.set(picked.to_string());
                        sig.pet_whisper.set(None);
                        sig.carousel.trigger_nod(avatar_clock.peek_time_secs());
                    }
                },
            ));

        let preset_default_bio = preset_bot_bio(&active_preset, locale);
        // Centered quiet single-line description input with matching focus-aware placeholder
        let desc_placeholder_slot = dynamic(move || {
            if sig.description.get().is_empty() && !sig.desc_focused.get() {
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .pointer_events(PointerEvents::None)
                    .child(
                        text(preset_default_bio)
                            .text_size(px(13.0))
                            .text_color(with_alpha(theme.fg_muted, 0.72))
                            .truncate(),
                    )
                    .into_element()
            } else {
                view().size(px(0.0)).into_element()
            }
        });
        let desc_input_wrap = view()
            .relative()
            .w_full()
            .min_h(px(22.0))
            .justify_center()
            .child(
                input()
                    .w_full()
                    .value(move || sig.description.get())
                    .caret_color(theme.fg)
                    .text_size(px(13.0))
                    .text_color(theme.fg_secondary)
                    .text_center()
                    .on_focus(move || sig.desc_focused.set(true))
                    .on_blur(move || sig.desc_focused.set(false))
                    .on_change(move |v: &str| sig.description.set(v.to_string())),
            )
            .child(desc_placeholder_slot);
        let desc_row = view().w_full().max_w(px(400.0)).child(desc_input_wrap);

        // Matte swatch dots (including theme-adaptive black/white) + rainbow custom color wheel trigger
        let mut color_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(9.0));
        for c in ALL_AVATAR_COLORS {
            let cp = bot_palette(c, theme.dark);
            let is_sel = cur_color == c;
            let mut dot = view().size(px(15.0)).rounded_full().bg(cp.accent);
            if c == BotAvatarColor::Monochrome {
                dot = dot.border_1().border_color(with_alpha(theme.fg, 0.16));
            }
            color_row = color_row.child(
                button()
                    .on_press(move || sig.color.set(c))
                    .size(px(22.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .border(px(if is_sel { 1.5 } else { 0.0 }))
                    .border_color(if is_sel {
                        theme.fg
                    } else {
                        rgba(0x00000000).into()
                    })
                    .cursor_pointer()
                    .transition_all()
                    .duration(140.0)
                    .hover(|s| s.scale(1.14))
                    .active(|s| s.scale(0.92))
                    .child(dot),
            );
        }

        let picker_open = cur_tray == Some(AdoptionTray::ColorPicker);
        color_row = color_row.child(rainbow_color_trigger(
            cur_color,
            picker_open,
            theme,
            22.0,
            15.0,
            move || {
                let was_open = sig
                    .open_tray
                    .with_untracked(|t| *t == Some(AdoptionTray::ColorPicker));
                if was_open {
                    sig.open_tray.set(None);
                } else {
                    sig.open_tray.set(Some(AdoptionTray::ColorPicker));
                }
            },
        ));

        let color_picker_el = if picker_open {
            Some(render_color_picker_panel(
                cur_color,
                sig.color_picker,
                locale,
                theme,
                move |picked| sig.color.set(picked),
                move || sig.open_tray.set(None),
            ))
        } else {
            None
        };

        let runtime_summary = summarize_runtime(
            snap.runtime_catalog.as_deref(),
            resolved_runtime.as_ref(),
            locale,
        );
        let runtime_icon = resolve_runtime_summary_icon(
            &runtime_summary,
            &snap.runtime_agent_icons,
            &snap.runtime_model_icons,
        );
        let rt_open = cur_tray == Some(AdoptionTray::Runtime);
        let mono_color = with_alpha(theme.fg, 0.88);
        let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);
        let rt_rest_bg = theme.surface_subtle;
        let rt_hover_bg = theme.surface_hover;
        let rt_active_bg = with_alpha(theme.fg, if theme.dark { 0.12 } else { 0.07 });
        let resolved_for_open = resolved_runtime.clone();
        let mut runtime_trigger = button()
            .on_press(move || {
                let next = if sig
                    .open_tray
                    .with_untracked(|t| *t == Some(AdoptionTray::Runtime))
                {
                    None
                } else {
                    sig.runtime_picker
                        .prepare_open("create-bot-studio", resolved_for_open.as_ref());
                    Some(AdoptionTray::Runtime)
                };
                sig.open_tray.set(next);
            })
            .h(px(30.0))
            .max_w(px(280.0))
            .px(px(10.0))
            .rounded_full()
            .bg(if rt_open { rt_active_bg } else { rt_rest_bg })
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(if rt_open { rt_active_bg } else { rt_hover_bg }))
            .child(render_brand_icon(
                runtime_icon,
                icons::sparkles(),
                15.0,
                semantic_blue,
                mono_color,
            ))
            .child(
                text(runtime_summary.provider_model_label)
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            );
        if let Some(effort) = runtime_summary.effort_label {
            runtime_trigger = runtime_trigger.child(
                text(effort)
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            );
        }
        runtime_trigger = runtime_trigger.child(
            svg(icons::chevron_down())
                .flex_shrink_0()
                .size(px(12.0))
                .text_color(theme.fg_muted),
        );

        // Single quiet inline preference bar
        let mut pref_bar = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(7.0))
            .child(runtime_trigger)
            .child(quiet_chip(
                format!(
                    "{} · {}",
                    locale.tr("Tone", "表达", "表達"),
                    reply_style_label(cur_reply, locale)
                ),
                None,
                None,
                cur_tray == Some(AdoptionTray::ReplyStyle),
                theme,
                move || {
                    let next = if sig
                        .open_tray
                        .with_untracked(|t| *t == Some(AdoptionTray::ReplyStyle))
                    {
                        None
                    } else {
                        Some(AdoptionTray::ReplyStyle)
                    };
                    sig.open_tray.set(next);
                },
            ))
            .child(quiet_chip(
                format!(
                    "{} · {}",
                    locale.tr("Autonomy", "自治", "自治"),
                    autonomy_label(cur_autonomy, locale)
                ),
                None,
                None,
                cur_tray == Some(AdoptionTray::Autonomy),
                theme,
                move || {
                    let next = if sig
                        .open_tray
                        .with_untracked(|t| *t == Some(AdoptionTray::Autonomy))
                    {
                        None
                    } else {
                        Some(AdoptionTray::Autonomy)
                    };
                    sig.open_tray.set(next);
                },
            ))
            .child(quiet_chip(
                if cur_delegate {
                    locale.tr("Code Worker · On", "编码 Worker · 开", "編碼 Worker · 開")
                } else {
                    locale.tr("Code Worker · Off", "编码 Worker · 关", "編碼 Worker · 關")
                },
                Some(if cur_delegate {
                    pal.accent
                } else {
                    with_alpha(theme.fg_muted, 0.4)
                }),
                None,
                false,
                theme,
                move || sig.delegate_code.set(!cur_delegate),
            ));

        if !snap.projects.is_empty() {
            let proj_label = if cur_projects.is_empty() {
                locale
                    .tr("Projects · All", "授权项目 · 全部", "授權專案 · 全部")
                    .to_string()
            } else {
                locale.tr_fmt(
                    "Projects · {count}",
                    "授权项目 · {count} 个",
                    "授權專案 · {count} 個",
                    &[("count", cur_projects.len().to_string())],
                )
            };
            pref_bar = pref_bar.child(quiet_chip(
                proj_label,
                None,
                Some(icons::folder()),
                cur_tray == Some(AdoptionTray::Projects),
                theme,
                move || {
                    let next = if sig
                        .open_tray
                        .with_untracked(|t| *t == Some(AdoptionTray::Projects))
                    {
                        None
                    } else {
                        Some(AdoptionTray::Projects)
                    };
                    sig.open_tray.set(next);
                },
            ));
        }

        if !snap.peer_instances.is_empty() {
            let remote_label = if cur_remote_grants.is_empty() {
                locale
                    .tr("Remote · None", "远程实例 · 无", "遠端實例 · 無")
                    .to_string()
            } else {
                locale.tr_fmt(
                    "Remote · {count}",
                    "远程实例 · {count} 项",
                    "遠端實例 · {count} 項",
                    &[("count", cur_remote_grants.len().to_string())],
                )
            };
            pref_bar = pref_bar.child(quiet_chip(
                remote_label,
                if cur_remote_grants.is_empty() {
                    None
                } else {
                    Some(pal.accent)
                },
                Some(icons::cpu()),
                cur_tray == Some(AdoptionTray::RemoteInstances),
                theme,
                move || {
                    let next = if sig
                        .open_tray
                        .with_untracked(|t| *t == Some(AdoptionTray::RemoteInstances))
                    {
                        None
                    } else {
                        Some(AdoptionTray::RemoteInstances)
                    };
                    sig.open_tray.set(next);
                },
            ));
        }

        // Shared single inline progressive-disclosure tray (only when a pref pill is open;
        // AdoptionTray::Runtime renders as a floating two-column overlay at the studio root).
        let active_tray_el = match cur_tray {
            None | Some(AdoptionTray::Runtime) => None,
            Some(AdoptionTray::ReplyStyle) => {
                let mut pills = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.0));
                for rs in [
                    BotReplyStyle::Concise,
                    BotReplyStyle::WarmDetailed,
                    BotReplyStyle::BulletPoints,
                    BotReplyStyle::ChattyBurst,
                ] {
                    let selected = cur_reply == rs;
                    pills = pills.child(quiet_chip(
                        reply_style_label(rs, locale),
                        if selected { Some(pal.accent) } else { None },
                        None,
                        selected,
                        theme,
                        move || {
                            sig.reply_style.set(rs);
                            sig.open_tray.set(None);
                        },
                    ));
                }
                Some(
                    view()
                        .w_full()
                        .p(px(14.0))
                        .rounded(px(14.0))
                        .bg(theme.surface_subtle)
                        .items_center()
                        .gap(px(8.0))
                        .child(pills)
                        .child(
                            text(locale.tr(
                                "Sets how this Bot structures replies and summaries.",
                                "设定这位 Bot 日常对话与汇总汇报的表达习惯。",
                                "設定這位 Bot 日常對話與彙總回報的表達習慣。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
            }
            Some(AdoptionTray::Autonomy) => {
                let mut pills = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.0));
                for au in [
                    BotAutonomyPreset::Cautious,
                    BotAutonomyPreset::StandardEngineering,
                    BotAutonomyPreset::HighAutonomy,
                ] {
                    let selected = cur_autonomy == au;
                    pills = pills.child(quiet_chip(
                        autonomy_label(au, locale),
                        if selected { Some(pal.accent) } else { None },
                        None,
                        selected,
                        theme,
                        move || {
                            sig.autonomy.set(au);
                            sig.open_tray.set(None);
                        },
                    ));
                }
                Some(
                    view()
                        .w_full()
                        .p(px(14.0))
                        .rounded(px(14.0))
                        .bg(theme.surface_subtle)
                        .items_center()
                        .gap(px(8.0))
                        .child(pills)
                        .child(
                            text(locale.tr(
                                "Controls when the Bot asks before running tools or routines.",
                                "控制 Bot 执行工具或例行任务前是否先向你确认。",
                                "控制 Bot 執行工具或例行任務前是否先向你確認。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
            }
            Some(AdoptionTray::Projects) => {
                let mut rows = view().w_full().gap(px(6.0));
                for proj in &snap.projects {
                    let checked = cur_projects.contains(&proj.id);
                    let pid = proj.id.clone();
                    rows = rows.child(
                        view()
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(10.0))
                            .bg(theme.surface_card)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        text(proj.name.clone())
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    )
                                    .child(
                                        text(proj.root_path.clone())
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                    ),
                            )
                            .child(toggle_switch(checked, pal.accent, theme, move || {
                                let mut next = sig.allowed_projects.get();
                                if let Some(pos) = next.iter().position(|x| x == &pid) {
                                    next.remove(pos);
                                } else {
                                    next.push(pid.clone());
                                }
                                sig.allowed_projects.set(next);
                            })),
                    );
                }
                Some(
                    view()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(14.0))
                        .bg(theme.surface_subtle)
                        .gap(px(8.0))
                        .child(
                            text(locale.tr(
                                "Leave all unchecked to allow workspace access as needed, or pick specific projects.",
                                "全部留空表示按需访问，也可仅授权指定项目。",
                                "全部留空表示按需存取，也可僅授權指定專案。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        )
                        .child(scroll().w_full().max_h(px(176.0)).child(rows)),
                )
            }
            Some(AdoptionTray::RemoteInstances) => {
                let mut rows = view().w_full().gap(px(6.0));
                for peer in &snap.peer_instances {
                    let instance_id = peer.instance_id.clone();
                    let worker_grant = cur_remote_grants.iter().find(|g| {
                        g.instance_id == instance_id
                            && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                            && g.target_id.is_none()
                    });
                    let worker_enabled = worker_grant.is_some();
                    let worker_allow_write = worker_grant.is_some_and(|g| g.allow_code_mutation);
                    let collab_enabled = cur_remote_grants.iter().any(|g| {
                        g.instance_id == instance_id
                            && g.grant_kind == BotRemoteGrantKind::PeerBot
                            && g.target_id.is_none()
                    });
                    let peer_supports_federation = peer.capabilities.is_empty()
                        || peer
                            .capabilities
                            .iter()
                            .any(|c| c == REMOTE_CAPABILITY_PEER_FEDERATION_V1);

                    let iid_worker = instance_id.clone();
                    let iid_write = instance_id.clone();
                    let iid_collab = instance_id.clone();

                    let mut header = view()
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
                                .flex_1()
                                .min_w(px(0.0))
                                .child(view().size(px(7.0)).rounded_full().bg(if peer.online {
                                    theme.success
                                } else {
                                    theme.fg_muted
                                }))
                                .child(
                                    text(peer.display_name.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(if peer.online {
                                locale.tr("Online", "在线", "在線")
                            } else {
                                locale.tr("Offline", "离线", "離線")
                            })
                            .text_size(px(10.5))
                            .text_color(if peer.online {
                                theme.success
                            } else {
                                theme.fg_muted
                            }),
                        );
                    if !peer_supports_federation {
                        header = header.child(badge_pill(
                            locale.tr("Upgrade peer", "需升级对端", "需升級對端"),
                            with_alpha(theme.warning, 0.14),
                            theme.warning,
                        ));
                    }

                    let mut worker_right = view().flex_row().items_center().gap(px(6.0));
                    if worker_enabled {
                        worker_right = worker_right.child(pill_button(
                            if worker_allow_write {
                                locale.tr("Code Write", "允许写代码", "允許寫程式碼")
                            } else {
                                locale.tr("Read-only", "仅只读", "僅唯讀")
                            },
                            None,
                            if worker_allow_write {
                                with_alpha(theme.warning, 0.16)
                            } else {
                                theme.surface_subtle
                            },
                            theme.surface_hover,
                            if worker_allow_write {
                                theme.warning
                            } else {
                                theme.fg_secondary
                            },
                            Some(theme.border_subtle),
                            move || {
                                let mut next = sig.remote_grants.get();
                                if let Some(entry) = next.iter_mut().find(|g| {
                                    g.instance_id == iid_write
                                        && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                                        && g.target_id.is_none()
                                }) {
                                    entry.allow_code_mutation = !entry.allow_code_mutation;
                                }
                                sig.remote_grants.set(next);
                            },
                        ));
                    }
                    worker_right = worker_right.child(toggle_switch(
                        worker_enabled,
                        pal.accent,
                        theme,
                        move || {
                            let mut next = sig.remote_grants.get();
                            if let Some(pos) = next.iter().position(|g| {
                                g.instance_id == iid_worker
                                    && g.grant_kind == BotRemoteGrantKind::WorkspaceProject
                                    && g.target_id.is_none()
                            }) {
                                next.remove(pos);
                            } else {
                                next.push(BotCreateRemoteGrantDraft {
                                    instance_id: iid_worker.clone(),
                                    grant_kind: BotRemoteGrantKind::WorkspaceProject,
                                    target_id: None,
                                    allow_code_mutation: false,
                                });
                            }
                            sig.remote_grants.set(next);
                        },
                    ));

                    let mut card = view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_card)
                        .gap(px(6.0))
                        .child(header)
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    text(locale.tr(
                                        "Remote Workers",
                                        "远程代码 Worker",
                                        "遠端程式碼 Worker",
                                    ))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_secondary),
                                )
                                .child(worker_right),
                        );

                    let collab_control = if peer_supports_federation {
                        toggle_switch(collab_enabled, pal.accent, theme, move || {
                            let mut next = sig.remote_grants.get();
                            if let Some(pos) = next.iter().position(|g| {
                                g.instance_id == iid_collab
                                    && g.grant_kind == BotRemoteGrantKind::PeerBot
                                    && g.target_id.is_none()
                            }) {
                                next.remove(pos);
                            } else {
                                next.push(BotCreateRemoteGrantDraft {
                                    instance_id: iid_collab.clone(),
                                    grant_kind: BotRemoteGrantKind::PeerBot,
                                    target_id: None,
                                    allow_code_mutation: false,
                                });
                            }
                            sig.remote_grants.set(next);
                        })
                        .into_element()
                    } else {
                        text(locale.tr("Unsupported", "不支持", "不支援"))
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted)
                            .into_element()
                    };

                    card = card.child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(locale.tr(
                                    "Bot Collaboration",
                                    "跨实例 Bot 协作",
                                    "跨實例 Bot 協作",
                                ))
                                .text_size(px(11.5))
                                .text_color(
                                    if peer_supports_federation {
                                        theme.fg_secondary
                                    } else {
                                        theme.fg_muted
                                    },
                                ),
                            )
                            .child(collab_control),
                    );
                    rows = rows.child(card);
                }
                Some(
                    view()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(14.0))
                        .bg(theme.surface_subtle)
                        .gap(px(8.0))
                        .child(
                            text(locale.tr(
                                "Explicitly authorize remote Vibex instances this Bot may delegate to. Off by default.",
                                "按需授权该 Bot 可委派的远程 Vibex 实例；默认全部关闭，可在创建后随时调整。",
                                "按需授權該 Bot 可委派的遠端 Vibex 實例；預設全部關閉，可在建立後隨時調整。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        )
                        .child(scroll().w_full().max_h(px(210.0)).child(rows)),
                )
            }
            Some(AdoptionTray::ColorPicker) => None,
        };

        // Stark monochrome Grok-style primary Adopt pill with small signature Bot dot
        let fallback_for_label = fallback_name.clone();
        let adopt_label_slot = dynamic(move || {
            let cur_name = sig.name.get();
            let display_adopt_name = if cur_name.trim().is_empty() {
                fallback_for_label.clone()
            } else {
                cur_name.trim().to_string()
            };
            let adopt_label = locale.tr_fmt(
                "Adopt {name}",
                "领养 {name}",
                "領養 {name}",
                &[("name", display_adopt_name)],
            );
            text(adopt_label)
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.primary_fg)
                .into_element()
        });
        let submit_custom = cur_custom.or_else(|| Some(active_preset.spec.clone()));
        let submit_projects = cur_projects;
        let submit_remote_grants = cur_remote_grants;
        let submit_runtime = resolved_runtime.clone();

        let adopt_cta = button()
            .on_mouse_enter(move |_ev: &MouseEvent| {
                sig.carousel.set_cta_hovered(true);
            })
            .on_mouse_leave(move |_ev: &MouseEvent| {
                sig.carousel.set_cta_hovered(false);
            })
            .on_press(move || {
                sig.carousel.set_cta_hovered(false);
                sig.open_tray.set(None);
                let raw_name = sig.name.get_untracked();
                let submit_name = if raw_name.trim().is_empty() {
                    fallback_name.clone()
                } else {
                    raw_name.trim().to_string()
                };
                let raw_desc = sig.description.get_untracked();
                let submit_desc = if raw_desc.trim().is_empty() {
                    preset_default_bio.to_string()
                } else {
                    raw_desc.trim().to_string()
                };
                b_create.send(BotSpaceCommand::CreateBot {
                    name: submit_name,
                    description: submit_desc,
                    custom_silhouette: submit_custom.clone(),
                    tile_color: cur_color,
                    reply_style: cur_reply,
                    autonomy_preset: cur_autonomy,
                    delegate_code_work: cur_delegate,
                    allowed_project_ids: submit_projects.clone(),
                    remote_grants: submit_remote_grants.clone(),
                    default_runtime: submit_runtime.clone(),
                });
            })
            .h(px(44.0))
            .px(px(28.0))
            .rounded_full()
            .bg(theme.primary)
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(9.0))
            .shadow_sm()
            .cursor_pointer()
            .transition_all()
            .duration(150.0)
            .hover(move |s| s.bg(theme.primary_hover).scale(1.02))
            .active(|s| s.scale(0.97))
            .child(
                view()
                    .size(px(8.5))
                    .rounded_full()
                    .bg(pal.accent)
                    .border_1()
                    .border_color(with_alpha(theme.primary_fg, 0.28)),
            )
            .child(adopt_label_slot);

        let mut sheet = view()
            .w_full()
            .max_w(px(560.0))
            .px(px(24.0))
            .pt(px(16.0))
            .pb(px(36.0))
            .items_center()
            .gap(px(16.0))
            .on_press(|| {})
            .child(name_row)
            .child(desc_row)
            .child(view().pt(px(2.0)).w_full().child(color_row));

        if let Some(picker) = color_picker_el {
            sheet = sheet.child(picker);
        }

        sheet = sheet.child(pref_bar);

        if let Some(tray) = active_tray_el {
            sheet = sheet.child(tray);
        }

        sheet.child(view().pt(px(8.0)).child(adopt_cta))
    } else {
        // Phase 0: Minimalist browsing headline + 3 role archetypes
        let archetypes = [
            (
                locale.tr("Engineering Partner", "工程搭档", "工程搭檔"),
                locale.tr(
                    "Tracks PRs, delegates focused fixes, and summarizes codebase changes.",
                    "跟进 PR、委派专项修复并汇总代码库变更。",
                    "跟進 PR、委派專項修復並彙總程式碼庫變更。",
                ),
                "preset-cube",
                BotAvatarColor::Indigo,
                BotReplyStyle::Concise,
                BotAutonomyPreset::StandardEngineering,
            ),
            (
                locale.tr("Research Analyst", "调研专家", "調研專家"),
                locale.tr(
                    "Synthesizes technical docs, benchmarks alternatives, and maintains topic notes.",
                    "梳理技术方案、对比选型并沉淀主题笔记。",
                    "梳理技術方案、對比選型並沉澱主題筆記。",
                ),
                "preset-gem",
                BotAvatarColor::Teal,
                BotReplyStyle::BulletPoints,
                BotAutonomyPreset::StandardEngineering,
            ),
            (
                locale.tr("Daily Chief of Staff", "日常助理", "日常助理"),
                locale.tr(
                    "Runs morning briefings, coordinates fellow Bots, and keeps priorities clear.",
                    "运行每日早报、协调其他 Bot 并梳理事项优先级。",
                    "執行每日早報、協調其他 Bot 並梳理事項優先級。",
                ),
                "preset-kitty",
                BotAvatarColor::Amber,
                BotReplyStyle::WarmDetailed,
                BotAutonomyPreset::HighAutonomy,
            ),
        ];

        let mut archetype_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(8.0));
        for (a_name, a_desc, a_preset_id, a_col, a_rs, a_au) in archetypes {
            let matched = presets
                .iter()
                .enumerate()
                .find(|(_, p)| p.spec.id == a_preset_id)
                .map(|(i, p)| (i, p.clone()));
            archetype_row = archetype_row.child(quiet_chip(
                a_name,
                None,
                Some(icons::sparkles()),
                false,
                theme,
                move || {
                    let now = avatar_clock.peek_time_secs();
                    sig.name.set(a_name.to_string());
                    sig.description.set(a_desc.to_string());
                    sig.color.set(a_col);
                    sig.reply_style.set(a_rs);
                    sig.autonomy.set(a_au);
                    sig.pet_whisper.set(None);
                    sig.preview_motion.set(AvatarMotionState::Idle);
                    if let Some((idx, preset)) = matched.clone() {
                        sig.selected_preset_idx.set(Some(idx));
                        sig.custom_silhouette.set(Some(preset.spec.clone()));
                        sig.carousel.center_preset(idx, preset_count, true);
                        sig.carousel.trigger_celebrate(&preset.spec.id, now, 1.85);
                    }
                    avatar_clock.trigger_cheering();
                },
            ));
        }

        let headline = if can_close {
            locale.tr("Pick a companion", "挑选一位专属伙伴", "挑選一位專屬夥伴")
        } else {
            locale.tr(
                "Adopt your first Bot",
                "领养你的第一位 Bot 伙伴",
                "領養你的第一位 Bot 夥伴",
            )
        };

        view()
            .w_full()
            .max_w(px(540.0))
            .px(px(24.0))
            .pt(px(16.0))
            .pb(px(36.0))
            .items_center()
            .gap(px(16.0))
            .child(
                text(headline)
                    .text_size(px(26.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .text_center(),
            )
            .child(
                view()
                    .w_full()
                    .pt(px(2.0))
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr(
                            "Or start from a role",
                            "或从角色模板开始",
                            "或從角色範本開始",
                        ))
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.8)),
                    )
                    .child(archetype_row),
            )
    };

    let mut root = view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .on_layout(move |bounds: &Bounds<Points>| {
            sig.carousel.set_root_width(bounds.size.width.0);
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            let mx = ev.position.x.0;
            let my = ev.position.y.0 - stage_y_offset;
            sig.carousel.set_global_cursor(Some((mx, my)));
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            sig.carousel.set_global_cursor(None);
        })
        .on_press(move || {
            if sig.open_tray.with_untracked(|t| t.is_some()) {
                sig.open_tray.set(None);
            } else if sig.selected_preset_idx.with_untracked(|s| s.is_some()) {
                sig.selected_preset_idx.set(None);
                sig.pet_whisper.set(None);
                sig.preview_motion.set(AvatarMotionState::Idle);
                sig.carousel.release_selection();
            }
        })
        .child(topbar)
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .items_center()
                    .pt(px(STAGE_TOP_PAD))
                    .child(stage)
                    .child(lower_content),
            ),
        );

    if cur_tray == Some(AdoptionTray::Runtime) {
        let b_fav = bridge.clone();
        let b_auth = bridge.clone();
        let b_refresh = bridge;
        root = root.child(
            view()
                .absolute()
                .inset(px(0.0))
                .z_index(20)
                .bg(with_alpha(theme.canvas_bg, 0.42))
                .items_center()
                .justify_center()
                .p(px(24.0))
                .on_press(move || sig.open_tray.set(None))
                .child(render_runtime_popover_card(
                    snap.runtime_catalog.as_deref(),
                    resolved_runtime.as_ref(),
                    &snap.saved_runtime_selections_by_agent,
                    &snap.runtime_agent_icons,
                    &snap.runtime_model_icons,
                    &snap.runtime_source_icons,
                    &snap.favorite_runtime_models,
                    &snap.runtime_selection_usage,
                    &snap.runtime_agent_order,
                    &snap.runtime_route_group_order,
                    "create-bot-studio",
                    locale,
                    theme,
                    sig.runtime_picker,
                    move |selection| {
                        sig.default_runtime.set(Some(selection));
                    },
                    move |agent_id, auth_source, model_key| {
                        b_fav.send(BotSpaceCommand::ToggleRuntimeModelFavorite {
                            agent_id,
                            auth_source,
                            model_key,
                        });
                    },
                    move |agent_id| {
                        sig.open_tray.set(None);
                        b_auth.send(BotSpaceCommand::OpenAgentAuthManagement(agent_id));
                    },
                    move || {
                        b_refresh.send(BotSpaceCommand::RefreshRuntimeCatalog);
                    },
                    move || {
                        sig.open_tray.set(None);
                    },
                )),
        );
    }

    root
}

pub(crate) fn doc_line_and_word_counts(content: &str) -> (usize, usize) {
    if content.is_empty() {
        return (0, 0);
    }
    let lines = content.lines().count().max(1);
    let mut words = 0usize;
    let mut in_latin_word = false;
    for ch in content.chars() {
        let is_cjk = matches!(
            ch as u32,
            0x4E00..=0x9FFF
                | 0x3400..=0x4DBF
                | 0x3040..=0x30FF
                | 0xAC00..=0xD7AF
        );
        if is_cjk {
            if in_latin_word {
                in_latin_word = false;
            }
            words += 1;
        } else if ch.is_alphanumeric() {
            if !in_latin_word {
                words += 1;
                in_latin_word = true;
            }
        } else {
            in_latin_word = false;
        }
    }
    (lines, words)
}

pub(crate) fn doc_breadcrumb_segments(
    doc: &BotDocEditorSnapshot,
    locale: BotSpaceLocale,
) -> (&'static str, String, String) {
    match &doc.target {
        BotDocTarget::Soul => (
            locale.tr("Settings", "设置", "設定"),
            locale.tr("Soul", "灵魂", "靈魂").to_string(),
            "SOUL.md".to_string(),
        ),
        BotDocTarget::GlobalMemory => (
            locale.tr("Knowledge", "知识库", "知識庫"),
            "MEMORY.md".to_string(),
            "MEMORY.md".to_string(),
        ),
        BotDocTarget::Topic { slug } => (
            locale.tr("Knowledge", "知识库", "知識庫"),
            if doc.title.trim().is_empty() {
                format!("{slug}.md")
            } else {
                doc.title.clone()
            },
            format!("{slug}.md"),
        ),
        BotDocTarget::NewTopic => (
            locale.tr("Knowledge", "知识库", "知識庫"),
            locale
                .tr("New Topic Note", "新建主题笔记", "新建主題筆記")
                .to_string(),
            locale.tr("New note", "新建笔记", "新建筆記").to_string(),
        ),
    }
}

/// Renders the inspector-embedded Markdown reader/editor for `SOUL.md`,
/// `MEMORY.md`, and Topic Notes.
pub fn render_doc_editor(
    doc: &BotDocEditorSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
    sig: BotDocEditorSignals,
) -> impl IntoElement {
    sig.sync_from(doc);

    let code_family = SharedString::from(appearance.code_font_family_or_default().to_string());
    let code_px = appearance.code_font_base_px();
    let code_weight = FontWeight(appearance.clamped_code_font_weight());

    let is_new_topic = matches!(doc.target, BotDocTarget::NewTopic);
    let is_editing = is_new_topic || sig.edit_mode.get();

    let (section_label, leaf_label, file_name) = doc_breadcrumb_segments(doc, locale);

    let b_close = bridge.clone();
    let b_close_crumb = bridge.clone();
    let b_save = bridge.clone();
    let b_save_key = bridge.clone();
    let b_open_ext = bridge.clone();
    let b_open_link = bridge.clone();
    let b_doc_sel = bridge.clone();
    let b_edit_clear_btn = bridge.clone();
    let b_edit_clear_dbl = bridge.clone();
    let b_edit_clear_footer = bridge.clone();

    let bot_id_save = doc.bot_id.clone();
    let target_save = doc.target.clone();
    let doc_content_saved = doc.content.clone();
    let doc_content_for_status = doc.content.clone();
    let doc_saving = doc.saving;
    let doc_max_lines = doc.max_lines;
    let doc_max_bytes = doc.max_bytes;

    let bot_id_key = doc.bot_id.clone();
    let target_key = doc.target.clone();

    let file_path_ext = doc.file_path.clone();
    let err_banner = doc.error.clone();

    let status_slot = dynamic(move || {
        let dirty = sig.content.get() != doc_content_for_status
            || (is_new_topic && !sig.title.get().trim().is_empty());
        let status_text = if doc_saving {
            locale.tr("Saving…", "保存中…", "儲存中…")
        } else if dirty {
            locale.tr("• Unsaved", "• 未保存", "• 未儲存")
        } else {
            locale.tr("✓ Saved", "✓ 已保存", "✓ 已儲存")
        };
        let status_color = if doc_saving {
            theme.primary
        } else if dirty {
            theme.warning
        } else {
            theme.fg_muted
        };
        text(status_text)
            .text_size(px(11.5))
            .text_color(status_color)
            .flex_shrink_0()
            .into_element()
    });

    let mut header_right = view().flex_row().items_center().gap(px(6.0));
    if !is_new_topic {
        let read_active = !is_editing;
        header_right = header_right.child(
            view()
                .flex_row()
                .items_center()
                .p(px(2.0))
                .rounded(px(8.0))
                .bg(theme.pill_track)
                .border_1()
                .border_color(theme.border_subtle)
                .child(
                    button()
                        .on_press(move || sig.edit_mode.set(false))
                        .px(px(9.0))
                        .h(px(24.0))
                        .rounded(px(6.0))
                        .bg(if read_active {
                            theme.surface_elevated
                        } else {
                            with_alpha(theme.surface_elevated, 0.0)
                        })
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(
                            text(locale.tr("Read", "阅读", "閱讀"))
                                .text_size(px(11.5))
                                .font_weight(if read_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if read_active {
                                    theme.fg
                                } else {
                                    theme.fg_muted
                                }),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            b_edit_clear_btn.set_active_bubble_selection("studio:doc", "");
                            sig.edit_mode.set(true);
                        })
                        .px(px(9.0))
                        .h(px(24.0))
                        .rounded(px(6.0))
                        .bg(if !read_active {
                            theme.surface_elevated
                        } else {
                            with_alpha(theme.surface_elevated, 0.0)
                        })
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(
                            text(locale.tr("Edit", "编辑", "編輯"))
                                .text_size(px(11.5))
                                .font_weight(if !read_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if !read_active {
                                    theme.fg
                                } else {
                                    theme.fg_muted
                                }),
                        ),
                ),
        );
    }

    if let Some(ext_path) = file_path_ext {
        header_right = header_right.child(icon_btn(
            icons::external_link(),
            26.0,
            13.5,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || b_open_ext.send(BotSpaceCommand::OpenPathExternal(ext_path.clone())),
        ));
    }

    let body_content: AnyElement = if is_editing {
        let mut edit_col = view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .p(px(14.0))
            .gap(px(10.0));
        if is_new_topic {
            edit_col = edit_col.child(styled_input(
                move || sig.title.get(),
                locale.tr(
                    "Topic title (e.g. Architecture Decisions)",
                    "主题标题（如：架构决策）",
                    "主題標題（如：架構決策）",
                ),
                theme.primary,
                theme,
                false,
                move |v| sig.title.set(v),
            ));
        }
        edit_col = edit_col.child(
            view().flex_1().min_h(px(0.0)).w_full().child(
                input()
                    .w_full()
                    .h_full()
                    .multiline(true)
                    .value(move || sig.content.get())
                    .placeholder(locale.tr(
                        "Write Markdown notes here…",
                        "在此编写 Markdown 内容…",
                        "在此編寫 Markdown 內容…",
                    ))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.primary)
                    .font_family(code_family)
                    .text_size(px(code_px))
                    .font_weight(code_weight)
                    .text_color(theme.fg)
                    .on_change(move |v: &str| sig.content.set(v.to_string()))
                    .on_key_down(move |ev: &KeyEvent| {
                        let cmd_or_ctrl = ev.modifiers.cmd || ev.modifiers.ctrl;
                        if cmd_or_ctrl && ev.key.eq_ignore_ascii_case("s") {
                            let cur_t = sig.title.get_untracked();
                            let cur_c = sig.content.get_untracked();
                            if !is_new_topic || !cur_t.trim().is_empty() {
                                b_save_key.send(BotSpaceCommand::SaveDocEditor {
                                    bot_id: bot_id_key.clone(),
                                    target: target_key.clone(),
                                    title: cur_t.trim().to_string(),
                                    content: cur_c,
                                });
                            }
                        }
                    }),
            ),
        );
        edit_col.into_element()
    } else {
        let read_body_text = sig.content.get();
        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(
                view()
                    .w_full()
                    .min_h(px(220.0))
                    .p(px(16.0))
                    .on_press(move || {
                        let now = Instant::now();
                        let is_double = sig.last_read_tap.with(|slot| {
                            let hit = slot.is_some_and(|prev| {
                                now.saturating_duration_since(prev).as_millis() <= 400
                            });
                            *slot = if hit { None } else { Some(now) };
                            hit
                        });
                        if is_double {
                            b_edit_clear_dbl.set_active_bubble_selection("studio:doc", "");
                            sig.edit_mode.set(true);
                        }
                    })
                    .child(if read_body_text.trim().is_empty() {
                        text(locale.tr(
                            "Empty document. Double-click to edit.",
                            "暂无内容，双击以编辑。",
                            "暫無內容，雙擊以編輯。",
                        ))
                        .text_size(px(13.0))
                        .text_color(theme.fg_muted)
                        .into_element()
                    } else {
                        let normalized_doc = vibex_ui::markdown::normalize_emphasized_autolinks(
                            &read_body_text,
                            false,
                        );
                        view()
                            .w_full()
                            .selectable(true)
                            .on_text_selection_change(move |ev: &TextSelectionEvent| {
                                b_doc_sel.set_active_bubble_selection("studio:doc", &ev.text);
                            })
                            .child(
                                text_view()
                                    .w_full()
                                    .markdown(normalized_doc)
                                    .selectable(false)
                                    .text_size(px(13.5))
                                    .line_height(px(21.5))
                                    .text_color(theme.fg)
                                    .on_link_press(
                                        move |ev: &nsh_base::text_view::TextViewLinkPressEvent| {
                                            b_open_link.send(BotSpaceCommand::OpenExternalUrl(
                                                ev.url.to_string(),
                                            ));
                                        },
                                    ),
                            )
                            .into_element()
                    }),
            )
            .into_element()
    };

    let footer: AnyElement = if is_editing {
        dynamic(move || {
            let cur_content = sig.content.get();
            let cur_title = sig.title.get();
            let dirty =
                cur_content != doc_content_saved || (is_new_topic && !cur_title.trim().is_empty());
            let (line_count, _) = doc_line_and_word_counts(&cur_content);
            let byte_count = cur_content.len();
            let can_save = !doc_saving
                && (!is_new_topic || !cur_title.trim().is_empty())
                && (is_new_topic || dirty);
            let b_save = b_save.clone();
            let bot_id_save = bot_id_save.clone();
            let target_save = target_save.clone();
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(format!(
                        "{line_count}/{doc_max_lines} · {} / {}",
                        format_bytes(byte_count as u64),
                        format_bytes(doc_max_bytes as u64),
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
                )
                .child(gradient_button(
                    if doc_saving {
                        locale.tr("Saving…", "保存中…", "儲存中…")
                    } else {
                        locale.tr("Save", "保存", "儲存")
                    },
                    Some(icons::check()),
                    theme.primary,
                    theme.primary_hover,
                    theme.primary_fg,
                    !can_save,
                    move || {
                        b_save.send(BotSpaceCommand::SaveDocEditor {
                            bot_id: bot_id_save.clone(),
                            target: target_save.clone(),
                            title: sig.title.get_untracked().trim().to_string(),
                            content: sig.content.get_untracked(),
                        });
                    },
                ))
                .into_element()
        })
        .into_element()
    } else {
        let (line_count, word_count) = doc_line_and_word_counts(&sig.content.get_untracked());
        let stats_label = locale.tr_fmt(
            "{lines} lines · {words} words",
            "{lines} 行 · {words} 个词",
            "{lines} 行 · {words} 個詞",
            &[
                ("lines", line_count.to_string()),
                ("words", word_count.to_string()),
            ],
        );
        view()
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(stats_label)
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            )
            .child(
                button()
                    .on_press(move || {
                        b_edit_clear_footer.set_active_bubble_selection("studio:doc", "");
                        sig.edit_mode.set(true);
                    })
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .child(
                        text(locale.tr("Double-click to edit", "双击以编辑", "雙擊以編輯"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    ),
            )
            .into_element()
    };

    let mut card = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .rounded(px(14.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(file_name)
                                .font_family(SharedString::from(
                                    appearance.code_font_family_or_default().to_string(),
                                ))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(status_slot),
                )
                .child(header_right),
        );

    if let Some(err) = err_banner {
        card = card.child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .bg(with_alpha(theme.danger, 0.12))
                .border_b_1()
                .border_color(with_alpha(theme.danger, 0.25))
                .child(text(err).text_size(px(11.5)).text_color(theme.danger)),
        );
    }

    card = card.child(body_content).child(footer);

    view()
        .size_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .w_full()
                .h(px(46.0))
                .pl(px(12.0))
                .pr(px(44.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(icon_btn(
                    icons::chevron_left(),
                    26.0,
                    15.0,
                    theme.fg_secondary,
                    theme.surface_hover,
                    None,
                    move || b_close.send(BotSpaceCommand::CloseDocEditor),
                ))
                .child(
                    button()
                        .on_press(move || b_close_crumb.send(BotSpaceCommand::CloseDocEditor))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .cursor_pointer()
                        .child(
                            text(format!("{} / {section_label} /", doc.bot_name))
                                .text_size(px(12.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        )
                        .child(
                            text(leaf_label)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .p(px(12.0))
                .child(card),
        )
}

/// Renders a workspace file preview embedded inside the right inspector drawer.
pub fn render_inspector_file_preview(
    bot_name: &str,
    preview: &BotFilePreviewSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let code_family = SharedString::from(appearance.code_font_family_or_default().to_string());
    let code_px = appearance.code_font_base_px();
    let code_weight = FontWeight(appearance.clamped_code_font_weight());

    let (line_count, _) = doc_line_and_word_counts(&preview.content);
    let byte_count = preview.content.len();
    let is_markdown =
        preview.name.rsplit('.').next().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
        });

    let b_close = bridge.clone();
    let b_close_crumb = bridge.clone();
    let b_copy = bridge.clone();
    let b_open_ext = bridge.clone();
    let b_open_link = bridge.clone();
    let b_preview_sel = bridge.clone();
    let copy_body = preview.content.clone();
    let open_path = preview.path.clone();

    let body: AnyElement = if is_markdown {
        let normalized_preview =
            vibex_ui::markdown::normalize_emphasized_autolinks(&preview.content, false);
        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(
                view()
                    .w_full()
                    .p(px(16.0))
                    .selectable(true)
                    .on_text_selection_change(move |ev: &TextSelectionEvent| {
                        b_preview_sel.set_active_bubble_selection("studio:preview", &ev.text);
                    })
                    .child(
                        text_view()
                            .w_full()
                            .markdown(normalized_preview)
                            .selectable(false)
                            .text_size(px(13.5))
                            .line_height(px(21.5))
                            .text_color(theme.fg)
                            .on_link_press(
                                move |ev: &nsh_base::text_view::TextViewLinkPressEvent| {
                                    b_open_link
                                        .send(BotSpaceCommand::OpenExternalUrl(ev.url.to_string()));
                                },
                            ),
                    ),
            )
            .into_element()
    } else {
        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .selectable(true)
                    .on_text_selection_change(move |ev: &TextSelectionEvent| {
                        b_preview_sel.set_active_bubble_selection("studio:preview", &ev.text);
                    })
                    .child(
                        text(preview.content.clone())
                            .font_family(code_family.clone())
                            .text_size(px(code_px))
                            .line_height(px(code_px * 1.5))
                            .font_weight(code_weight)
                            .text_color(theme.fg_secondary),
                    ),
            )
            .into_element()
    };

    let card = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .rounded(px(14.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .overflow_hidden()
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(preview.name.clone())
                                .font_family(code_family)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(when(
                            {
                                let truncated = preview.truncated;
                                move || truncated
                            },
                            move || {
                                badge_pill(
                                    locale.tr("Truncated", "已截断", "已截斷"),
                                    with_alpha(theme.warning, 0.14),
                                    theme.warning,
                                )
                            },
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(icon_btn(
                            icons::copy(),
                            26.0,
                            13.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || b_copy.send(BotSpaceCommand::CopyText(copy_body.clone())),
                        ))
                        .child(icon_btn(
                            icons::external_link(),
                            26.0,
                            13.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || {
                                b_open_ext
                                    .send(BotSpaceCommand::OpenPathExternal(open_path.clone()))
                            },
                        )),
                ),
        )
        .child(body)
        .child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(format!(
                        "{} · {}",
                        locale.tr_fmt(
                            "{lines} lines",
                            "{lines} 行",
                            "{lines} 行",
                            &[("lines", line_count.to_string())],
                        ),
                        format_bytes(byte_count as u64),
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(preview.path.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    view()
        .size_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .w_full()
                .h(px(46.0))
                .pl(px(12.0))
                .pr(px(44.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(icon_btn(
                    icons::chevron_left(),
                    26.0,
                    15.0,
                    theme.fg_secondary,
                    theme.surface_hover,
                    None,
                    move || b_close.send(BotSpaceCommand::CloseFilePreview),
                ))
                .child(
                    button()
                        .on_press(move || b_close_crumb.send(BotSpaceCommand::CloseFilePreview))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .cursor_pointer()
                        .child(
                            text(format!(
                                "{bot_name} / {} /",
                                locale.tr("Computer", "电脑", "電腦")
                            ))
                            .text_size(px(12.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        )
                        .child(
                            text(preview.name.clone())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .p(px(12.0))
                .child(card),
        )
}

/// Renders the Idle Bots Cleanup review modal.
pub fn render_idle_cleanup_modal(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    selected_idle: Signal<Vec<BotId>>,
) -> impl IntoElement {
    let locale = snap.locale;
    let selected = selected_idle.get();

    let mut list = view().w_full().gap(px(6.0));
    for cand in &snap.idle_bots {
        let is_sel = selected.contains(&cand.bot_id);
        let id_toggle = cand.bot_id.clone();
        let days_label = locale.tr_fmt(
            "{days}d idle",
            "已闲置 {days} 天",
            "已閒置 {days} 天",
            &[("days", cand.idle_days.to_string())],
        );
        list = list.child(
            button()
                .on_press(move || {
                    let mut next = selected_idle.get();
                    if let Some(pos) = next.iter().position(|x| x == &id_toggle) {
                        next.remove(pos);
                    } else {
                        next.push(id_toggle.clone());
                    }
                    selected_idle.set(next);
                })
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(12.0))
                .bg(if is_sel {
                    with_alpha(theme.danger, 0.14)
                } else {
                    theme.surface_subtle
                })
                .flex_row()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .child(
                    text(cand.name.clone())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(badge_pill(
                    days_label,
                    with_alpha(theme.warning, 0.14),
                    theme.warning,
                )),
        );
    }

    let b_close_bg = bridge.clone();
    let b_close_x = bridge.clone();
    let b_close_btn = bridge.clone();
    let b_archive = bridge;
    let to_archive = selected;

    view()
        .absolute()
        .inset(px(0.0))
        .bg(theme.scrim)
        .items_center()
        .justify_center()
        .p(px(32.0))
        .on_press(move || b_close_bg.send(BotSpaceCommand::CloseIdleReview))
        .child(
            view()
                .w_full()
                .max_w(px(460.0))
                .rounded(px(20.0))
                .bg(theme.surface_elevated)
                .shadow_xl()
                .p(px(20.0))
                .gap(px(14.0))
                .on_press(|| {})
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Idle Bots Cleanup", "闲置 Bot 清理", "閒置 Bot 清理"))
                                .text_size(px(15.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.fg),
                        )
                        .child(icon_btn(
                            icons::x_mark(),
                            28.0,
                            14.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || b_close_x.send(BotSpaceCommand::CloseIdleReview),
                        )),
                )
                .child(
                    text(locale.tr(
                        "Select inactive Bots to archive. Their files remain untouched on disk.",
                        "选择长期未活跃的 Bot 进行归档，本地文件不会被删除。",
                        "選擇長期未活躍的 Bot 進行封存，本機檔案不會被刪除。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .child(list)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(pill_button(
                            locale.tr("Close", "关闭", "關閉"),
                            None,
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || b_close_btn.send(BotSpaceCommand::CloseIdleReview),
                        ))
                        .child(gradient_button(
                            locale.tr("Archive Selected", "归档所选", "封存所選"),
                            Some(icons::trash()),
                            theme.danger,
                            theme.danger,
                            theme.danger_fg,
                            to_archive.is_empty(),
                            move || {
                                b_archive
                                    .send(BotSpaceCommand::ArchiveIdleBots(to_archive.clone()));
                                selected_idle.set(Vec::new());
                                b_archive.send(BotSpaceCommand::CloseIdleReview);
                            },
                        )),
                ),
        )
}

/// Formats the primary creation status title shown beneath the animated Bot.
pub fn creating_bot_status_text(name: &str, locale: BotSpaceLocale) -> String {
    let trimmed = name.trim();
    let display = if trimmed.is_empty() { "Bot" } else { trimmed };
    locale.tr_fmt(
        "Creating {name}...",
        "正在创建 {name} 中...",
        "正在建立 {name} 中...",
        &[("name", display.to_string())],
    )
}

/// Full-canvas animated waiting view shown while a newly adopted Bot is being
/// initialized (workspace creation, memory seeding, and home session setup).
pub fn render_creating_bot_stage(
    creating: &BotCreatingSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let spec = resolve_bot_silhouette(&creating.avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let palette = AvatarRenderPalette::from_bot_color(creating.avatar.tile_color, theme.dark);
    let pal = bot_palette(creating.avatar.tile_color, theme.dark);
    let seed = hash_seed(&creating.name);
    let status_title = creating_bot_status_text(&creating.name, locale);
    let subtitle = locale.tr(
        "Initializing workspace and memory",
        "正在初始化专属工作区与记忆空间",
        "正在初始化專屬工作區與記憶空間",
    );
    let shadow_color: Hsla = if theme.dark {
        rgba(0x00000066).into()
    } else {
        rgba(0x0F172A1E).into()
    };

    const STAGE_W: f32 = 220.0;
    const STAGE_H: f32 = 216.0;
    const AVATAR_SIZE: f32 = 132.0;
    let accent = pal.accent;

    let orbit_key = format!("creating:{seed}");
    let grant_key = orbit_key.clone();
    let move_key = orbit_key.clone();
    let release_key = orbit_key.clone();
    let terminate_key = orbit_key.clone();
    let paint_orbit_key = orbit_key;

    let hero_canvas = view()
        .w(px(STAGE_W))
        .h(px(STAGE_H))
        .cursor(Cursor::Grab)
        .claim_touches(TouchClaim::on_move().ask(claim_avatar_orbit_drag))
        .keep_touches(true)
        .on_responder_grant(move |ev: &ResponderEvent| {
            let now = avatar_clock.peek_time_secs();
            with_orbit_state(&grant_key, |o| {
                o.begin_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0, now);
            });
            avatar_clock.trigger_repaint();
        })
        .on_responder_move(move |ev: &ResponderEvent| {
            with_orbit_state(&move_key, |o| {
                o.update_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0);
            });
            avatar_clock.trigger_repaint();
        })
        .on_responder_release(move |ev: &ResponderEvent| {
            let now = avatar_clock.peek_time_secs();
            with_orbit_state(&release_key, |o| {
                o.end_drag(ev.gesture.vx, ev.gesture.vy, now);
            });
            avatar_clock.trigger_repaint();
        })
        .on_responder_terminate(move |ev: &ResponderEvent| {
            let now = avatar_clock.peek_time_secs();
            with_orbit_state(&terminate_key, |o| {
                o.end_drag(ev.gesture.vx, ev.gesture.vy, now);
            });
            avatar_clock.trigger_repaint();
        })
        .child(
            canvas(move || {
                let reduced = crate::effective_reduce_motion();
                let t = avatar_clock.time_secs();
                avatar_clock.observe_repaint();
                let cx = STAGE_W * 0.5;
                let cy = 98.0_f32;
                let mut p = Painter::new();

                // 1. Soft breathing concentric aura ripples behind the Bot
                if !reduced {
                    for ring_idx in 0..2 {
                        let phase = (t * 0.55 + ring_idx as f32 * 0.5).fract();
                        let radius = 50.0 + phase * 42.0;
                        let alpha = (1.0 - phase).powf(1.6) * if theme.dark { 0.28 } else { 0.22 };
                        p = p
                            .begin_path()
                            .arc(cx, cy, radius, 0.0, std::f32::consts::TAU)
                            .close_path()
                            .stroke_color(with_alpha(accent, alpha))
                            .line_width(1.6)
                            .stroke();
                    }
                }

                // 2. Subtle ambient glow disc + orbiting luminous progress arc
                p = p
                    .begin_path()
                    .arc(cx, cy, 62.0, 0.0, std::f32::consts::TAU)
                    .close_path()
                    .fill_color(with_alpha(accent, if theme.dark { 0.08 } else { 0.07 }))
                    .fill();

                let arc_start = if reduced { -1.1 } else { t * 2.1 };
                let arc_sweep = 1.65_f32;
                p = p
                    .begin_path()
                    .arc(cx, cy, 70.0, arc_start, arc_start + arc_sweep)
                    .stroke_color(with_alpha(accent, if theme.dark { 0.62 } else { 0.52 }))
                    .line_width(2.2)
                    .line_cap(LineCap::Round)
                    .stroke();

                // 3. Lively working + eager volumetric 3D Bot pose (with user 3D orbit drag)
                let mut pose = compute_pose(
                    AvatarMotionState::Working,
                    t,
                    seed,
                    AvatarMood::Eager,
                    None,
                    reduced,
                );
                with_orbit_state(&paint_orbit_key, |o| {
                    o.step(t, reduced);
                    o.apply_to_pose(&mut pose);
                });
                let frame = project_frame(&volume, &pose, palette);

                // 4. Floating elliptical floor shadow reacting to the Bot's vertical bob
                let lift_factor = ((-pose.offset_y).max(0.0) / 16.0).clamp(0.0, 0.48);
                let shadow_rx = (AVATAR_SIZE * 0.27) * (1.0 - lift_factor * 0.42);
                let shadow_ry = 5.6 * (1.0 - lift_factor * 0.32);
                p = p
                    .begin_path()
                    .ellipse(
                        point(px(cx), px(188.0)),
                        size(px(shadow_rx), px(shadow_ry)),
                        radians(0.0),
                        radians(0.0),
                        radians(std::f32::consts::TAU),
                        false,
                    )
                    .close_path()
                    .fill_color(shadow_color)
                    .fill();

                // 5. Paint spotless volumetric 3D Bot figurine
                paint_avatar_frame_into(
                    p,
                    &frame,
                    cx - AVATAR_SIZE * 0.5,
                    cy - AVATAR_SIZE * 0.5,
                    AVATAR_SIZE,
                    false,
                )
            })
            .w(px(STAGE_W))
            .h(px(STAGE_H)),
        );

    // Smooth 3-dot wave progress indicator underneath the caption
    let dots_canvas = canvas(move || {
        let reduced = crate::effective_reduce_motion();
        let t = avatar_clock.time_secs();
        let mut p = Painter::new();
        for i in 0..3 {
            let x = 10.0 + i as f32 * 14.0;
            let wave = if reduced {
                0.5
            } else {
                ((t * 4.4 - i as f32 * 0.85).sin() * 0.5 + 0.5).clamp(0.0, 1.0)
            };
            let y = 7.5 - wave * 3.0;
            let r = 2.4 + wave * 0.8;
            let alpha = 0.32 + wave * 0.68;
            p = p
                .begin_path()
                .arc(x, y, r, 0.0, std::f32::consts::TAU)
                .close_path()
                .fill_color(with_alpha(accent, alpha))
                .fill();
        }
        p
    })
    .w(px(48.0))
    .h(px(12.0));

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .items_center()
        .justify_center()
        .px(px(24.0))
        .gap(px(12.0))
        .child(hero_canvas)
        .child(
            text(status_title)
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .text_center(),
        )
        .child(
            text(subtitle)
                .text_size(px(13.0))
                .text_color(theme.fg_muted)
                .text_center(),
        )
        .child(view().pt(px(4.0)).child(dots_canvas))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creating_bot_status_text_formats_per_locale() {
        assert_eq!(
            creating_bot_status_text("晶石", BotSpaceLocale::ZhCn),
            "正在创建 晶石 中..."
        );
        assert_eq!(
            creating_bot_status_text("晶石", BotSpaceLocale::ZhTw),
            "正在建立 晶石 中..."
        );
        assert_eq!(
            creating_bot_status_text("Atlas", BotSpaceLocale::En),
            "Creating Atlas..."
        );
        assert_eq!(
            creating_bot_status_text("   ", BotSpaceLocale::ZhCn),
            "正在创建 Bot 中..."
        );
    }
}
