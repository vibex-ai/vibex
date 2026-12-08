//! Full-canvas Bot Creation Studio, MEMORY.md / SOUL.md / Topic Note Editor,
//! Workspace File Preview modal, and Idle Bots Cleanup modal in NSH.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    BotAutonomyPreset, BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState, BotId,
    BotMascotSpecies, BotReplyStyle, BotSilhouetteSpec, ProjectId,
};
use vibex_ui::bot_avatar::{
    gallery_presets, mascot_silhouette, parse_silhouette_json, to_silhouette_json,
};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live},
    bridge::{
        BotDocEditorSnapshot, BotDocTarget, BotFilePreviewSnapshot, BotSpaceBridge,
        BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    },
    carousel::{AvatarCarouselSignals, avatar_preset_carousel},
    controls::{
        badge_pill, choice_pill, format_bytes, gradient_button, icon_btn, pill_button,
        section_header, toggle_switch,
    },
    icons,
    inspector::styled_input,
    theme::{
        ALL_AVATAR_COLORS, SpaceTheme, autonomy_label, bot_palette, reply_style_label, with_alpha,
    },
};

#[derive(Clone, Copy)]
pub struct BotCreateSignals {
    pub name: Signal<String>,
    pub description: Signal<String>,
    pub species: Signal<BotMascotSpecies>,
    pub custom_silhouette: Signal<Option<BotSilhouetteSpec>>,
    pub custom_json_open: Signal<bool>,
    pub custom_json_text: Signal<String>,
    pub custom_json_error: Signal<Option<String>>,
    pub preview_expression: Signal<BotExpressionState>,
    pub color: Signal<BotAvatarColor>,
    pub reply_style: Signal<BotReplyStyle>,
    pub autonomy: Signal<BotAutonomyPreset>,
    pub delegate_code: Signal<bool>,
    pub allowed_projects: Signal<Vec<ProjectId>>,
    pub carousel: AvatarCarouselSignals,
}

impl BotCreateSignals {
    pub fn new() -> Self {
        let initial = gallery_presets().into_iter().next();
        Self {
            name: signal(String::new()),
            description: signal(String::new()),
            species: signal(BotMascotSpecies::Fox),
            custom_silhouette: signal(initial.as_ref().map(|p| p.spec.clone())),
            custom_json_open: signal(false),
            custom_json_text: signal(String::new()),
            custom_json_error: signal(None),
            preview_expression: signal(BotExpressionState::Idle),
            color: signal(
                initial
                    .map(|p| p.default_color)
                    .unwrap_or(BotAvatarColor::Coral),
            ),
            reply_style: signal(BotReplyStyle::WarmDetailed),
            autonomy: signal(BotAutonomyPreset::StandardEngineering),
            delegate_code: signal(true),
            allowed_projects: signal(Vec::new()),
            carousel: AvatarCarouselSignals::new(),
        }
    }

    pub fn reset(&self) {
        let initial = gallery_presets().into_iter().next();
        self.name.set(String::new());
        self.description.set(String::new());
        self.species.set(BotMascotSpecies::Fox);
        self.custom_silhouette
            .set(initial.as_ref().map(|p| p.spec.clone()));
        self.custom_json_open.set(false);
        self.custom_json_text.set(String::new());
        self.custom_json_error.set(None);
        self.preview_expression.set(BotExpressionState::Idle);
        self.color.set(
            initial
                .map(|p| p.default_color)
                .unwrap_or(BotAvatarColor::Coral),
        );
        self.reply_style.set(BotReplyStyle::WarmDetailed);
        self.autonomy.set(BotAutonomyPreset::StandardEngineering);
        self.delegate_code.set(true);
        self.allowed_projects.set(Vec::new());
        self.carousel.reset();
    }
}

#[derive(Clone, Copy)]
pub struct BotDocEditorSignals {
    pub synced_key: Signal<Option<String>>,
    pub title: Signal<String>,
    pub content: Signal<String>,
}

impl BotDocEditorSignals {
    pub fn new() -> Self {
        Self {
            synced_key: signal(None),
            title: signal(String::new()),
            content: signal(String::new()),
        }
    }

    pub fn sync_from(&self, doc: &BotDocEditorSnapshot) {
        let key = format!("{}:{:?}:{}", doc.bot_id.as_str(), doc.target, doc.title);
        if self.synced_key.get().as_deref() != Some(key.as_str()) {
            self.synced_key.set(Some(key));
            self.title.set(doc.title.clone());
            self.content.set(doc.content.clone());
        }
    }
}

/// Renders the full-canvas NSH Bot Creation Studio.
pub fn render_create_bot_studio(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotCreateSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let cur_name = sig.name.get();
    let cur_desc = sig.description.get();
    let cur_species = sig.species.get();
    let cur_custom = sig.custom_silhouette.get();
    let cur_json_open = sig.custom_json_open.get();
    let cur_json_text = sig.custom_json_text.get();
    let cur_json_err = sig.custom_json_error.get();
    let cur_preview_expr = sig.preview_expression.get();
    let cur_color = sig.color.get();
    let cur_reply = sig.reply_style.get();
    let cur_autonomy = sig.autonomy.get();
    let cur_delegate = sig.delegate_code.get();
    let cur_projects = sig.allowed_projects.get();

    let pal = bot_palette(cur_color, theme.dark);
    let preview_avatar = BotAvatar {
        kind: match &cur_custom {
            Some(spec) => BotAvatarKind::Silhouette { spec: spec.clone() },
            None => BotAvatarKind::Mascot {
                species: cur_species,
            },
        },
        tile_color: cur_color,
        outfit: None,
        revision: 1,
    };

    let b_close = bridge.clone();
    let b_create = bridge.clone();
    let can_create = !cur_name.trim().is_empty();

    // Quick-start archetype presets
    let presets = [
        (
            locale.tr("Engineering Partner", "工程搭档", "工程搭檔"),
            locale.tr(
                "Tracks PRs, delegates focused fixes, and summarizes codebase changes.",
                "跟进 PR、委派专项修复并汇总代码库变更。",
                "跟進 PR、委派專項修復並彙總程式碼庫變更。",
            ),
            BotMascotSpecies::Fox,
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
            BotMascotSpecies::Owl,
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
            BotMascotSpecies::Cat,
            "preset-kitty",
            BotAvatarColor::Coral,
            BotReplyStyle::WarmDetailed,
            BotAutonomyPreset::HighAutonomy,
        ),
    ];

    let mut presets_row = view().w_full().flex_row().flex_wrap().gap(px(8.0));
    for (p_name, p_desc, p_sp, p_preset_id, p_col, p_rs, p_au) in presets {
        let pp = bot_palette(p_col, theme.dark);
        let p_spec = vibex_ui::bot_avatar::gallery_silhouette_by_id(p_preset_id);
        presets_row = presets_row.child(
            button()
                .on_press(move || {
                    sig.name.set(p_name.to_string());
                    sig.description.set(p_desc.to_string());
                    sig.species.set(p_sp);
                    sig.custom_silhouette.set(p_spec.clone());
                    sig.custom_json_error.set(None);
                    sig.color.set(p_col);
                    sig.reply_style.set(p_rs);
                    sig.autonomy.set(p_au);
                    avatar_clock.trigger_cheering();
                })
                .px(px(12.0))
                .py(px(7.0))
                .rounded_full()
                .bg(pp.soft_tint)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.86))
                .active(|s| s.scale(0.96))
                .child(svg(icons::sparkles()).size(px(12.0)).text_color(pp.accent))
                .child(
                    text(p_name)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pp.accent),
                ),
        );
    }

    let mut color_swatches = view().w_full().flex_row().flex_wrap().gap(px(9.0));
    for c in ALL_AVATAR_COLORS {
        let cp = bot_palette(c, theme.dark);
        let is_sel = cur_color == c;
        color_swatches = color_swatches.child(
            button()
                .on_press(move || sig.color.set(c))
                .size(px(28.0))
                .rounded_full()
                .bg_linear_to_br()
                .gradient_from(cp.grad_from)
                .gradient_to(cp.grad_to)
                .border_2()
                .border_color(if is_sel {
                    theme.fg
                } else {
                    rgba(0x00000000).into()
                })
                .shadow_xs()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .hover(|s| s.scale(1.12))
                .active(|s| s.scale(0.92)),
        );
    }

    let selected_preset_id = cur_custom.as_ref().map(|c| c.id.clone());
    let preset_carousel = avatar_preset_carousel(
        selected_preset_id,
        cur_color,
        locale,
        theme,
        avatar_clock,
        sig.carousel,
        false,
        move |preset| {
            sig.custom_silhouette.set(Some(preset.spec.clone()));
            sig.color.set(preset.default_color);
            sig.custom_json_error.set(None);
            if sig.custom_json_open.with_untracked(|v| *v) {
                sig.custom_json_text.set(to_silhouette_json(&preset.spec));
            }
        },
    );

    // Interactive state preview selector strip so users can watch every 3D animation live
    let mut state_strip = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .justify_center()
        .gap(px(5.0));
    let preview_states = [
        (BotExpressionState::Idle, locale.tr("Idle", "待机", "待機")),
        (
            BotExpressionState::Working,
            locale.tr("Working", "工作中", "工作中"),
        ),
        (
            BotExpressionState::NeedsYou,
            locale.tr("Needs you", "待确认", "待確認"),
        ),
        (
            BotExpressionState::Waiting,
            locale.tr("Waiting", "等待中", "等待中"),
        ),
        (
            BotExpressionState::Paused,
            locale.tr("Paused", "已暂停", "已暫停"),
        ),
        (
            BotExpressionState::Celebration,
            locale.tr("Done", "完成", "完成"),
        ),
    ];
    for (expr, lbl) in preview_states {
        state_strip = state_strip.child(choice_pill(
            lbl,
            cur_preview_expr == expr,
            pal.accent,
            pal.soft_tint,
            theme,
            move || sig.preview_expression.set(expr),
        ));
    }

    let template_source = cur_custom
        .clone()
        .unwrap_or_else(|| mascot_silhouette(cur_species));
    let template_json = to_silhouette_json(&template_source);
    let custom_json_drawer = {
        let mut box_el = view().w_full().gap(px(8.0));
        box_el = box_el.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Custom Silhouette JSON", "自定义剪影 JSON", "自訂剪影 JSON"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(pill_button(
                    if cur_json_open {
                        locale.tr("Hide JSON", "收起 JSON", "收合 JSON")
                    } else {
                        locale.tr("Custom JSON", "导入自定义 JSON", "匯入自訂 JSON")
                    },
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    pal.accent,
                    Some(theme.border_subtle),
                    move || {
                        let next_open = !sig.custom_json_open.get();
                        if next_open && sig.custom_json_text.get().trim().is_empty() {
                            sig.custom_json_text.set(template_json.clone());
                        }
                        sig.custom_json_open.set(next_open);
                    },
                )),
        );

        if cur_json_open {
            let mut panel = view()
                .w_full()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "Paste a 0..100 monochrome SVG silhouette JSON ({ version: 1, id, name, body: { path }, eyes: { x, y, spacing, scale } }).",
                        "粘贴 0..100 单色 SVG 剪影 JSON（含 id、name、body.path 与 eyes 参数），自动生成 3D 体积与状态动效。",
                        "貼上 0..100 單色 SVG 剪影 JSON（含 id、name、body.path 與 eyes 參數），自動生成 3D 體積與狀態動效。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                )
                .child(styled_input(
                    cur_json_text,
                    "{ \"version\": 1, \"id\": \"custom-bot\", ... }",
                    pal.accent,
                    theme,
                    true,
                    move |raw| {
                        sig.custom_json_text.set(raw.clone());
                        if raw.trim().is_empty() {
                            sig.custom_json_error.set(None);
                            sig.custom_silhouette.set(None);
                        } else {
                            match parse_silhouette_json(&raw) {
                                Ok(valid) => {
                                    sig.custom_silhouette.set(Some(valid.spec));
                                    sig.custom_json_error.set(None);
                                }
                                Err(errs) => {
                                    sig.custom_json_error.set(errs.into_iter().next());
                                }
                            }
                        }
                    },
                ));

            if let Some(err) = cur_json_err {
                panel = panel.child(text(err).text_size(px(11.0)).text_color(theme.danger));
            } else if let Some(active_spec) = &cur_custom {
                panel = panel.child(
                    text(format!(
                        "{}: {}",
                        locale.tr("Active silhouette", "当前剪影", "目前剪影"),
                        active_spec.name
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.accent),
                );
            }

            box_el = box_el.child(panel);
        }

        box_el
    };

    let mut reply_pills = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    for rs in [
        BotReplyStyle::Concise,
        BotReplyStyle::WarmDetailed,
        BotReplyStyle::BulletPoints,
    ] {
        reply_pills = reply_pills.child(choice_pill(
            reply_style_label(rs, locale),
            cur_reply == rs,
            pal.accent,
            pal.soft_tint,
            theme,
            move || sig.reply_style.set(rs),
        ));
    }

    let mut autonomy_pills = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    for au in [
        BotAutonomyPreset::Cautious,
        BotAutonomyPreset::StandardEngineering,
        BotAutonomyPreset::HighAutonomy,
    ] {
        autonomy_pills = autonomy_pills.child(choice_pill(
            autonomy_label(au, locale),
            cur_autonomy == au,
            pal.accent,
            pal.soft_tint,
            theme,
            move || sig.autonomy.set(au),
        ));
    }

    let mut projects_section = view().w_full().gap(px(6.0));
    if !snap.projects.is_empty() {
        projects_section = projects_section.child(section_header(
            locale.tr(
                "Authorized Projects (optional)",
                "授权项目（可选）",
                "授權專案（可選）",
            ),
            theme,
        ));
        for proj in &snap.projects {
            let checked = cur_projects.contains(&proj.id);
            let pid = proj.id.clone();
            projects_section = projects_section.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(11.0))
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_between()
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
    }

    let name_submit = cur_name.clone();
    let desc_submit = cur_desc.clone();
    let projects_submit = cur_projects.clone();
    let custom_submit = cur_custom.clone();

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .h(px(62.0))
                .px(px(22.0))
                .bg(theme.glass_header_bg)
                .backdrop_blur(px(18.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("Create a Bot", "创建新 Bot", "建立新 Bot"))
                        .text_size(px(15.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.fg),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    30.0,
                    15.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_close.send(BotSpaceCommand::CloseSubView),
                )),
        )
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view().w_full().items_center().child(
                    view()
                        .w_full()
                        .max_w(px(640.0))
                        .px(px(24.0))
                        .py(px(24.0))
                        .gap(px(18.0))
                        // Live volumetric 3D animated avatar preview
                        .child(
                            view()
                                .w_full()
                                .py(px(18.0))
                                .px(px(16.0))
                                .rounded(px(20.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .shadow_xs()
                                .items_center()
                                .gap(px(10.0))
                                .child(view().p(px(8.0)).rounded_full().bg(pal.soft_tint).child(
                                    bot_avatar_live(
                                        "studio-preview",
                                        &preview_avatar,
                                        cur_preview_expr,
                                        88.0,
                                        theme.dark,
                                        true,
                                        avatar_clock,
                                    ),
                                ))
                                .child(
                                    text(if cur_name.trim().is_empty() {
                                        locale
                                            .tr("Your new Bot", "你的新 Bot", "你的新 Bot")
                                            .to_string()
                                    } else {
                                        cur_name.clone()
                                    })
                                    .text_size(px(18.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.fg),
                                )
                                .child(state_strip)
                                .child(presets_row),
                        )
                        // Identity fields
                        .child(
                            view()
                                .w_full()
                                .p(px(16.0))
                                .rounded(px(16.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .gap(px(12.0))
                                .child(section_header(
                                    locale.tr("Identity", "基础信息", "基礎資訊"),
                                    theme,
                                ))
                                .child(styled_input(
                                    cur_name,
                                    locale.tr(
                                        "Give your Bot a name…",
                                        "给 Bot 起个名字…",
                                        "幫 Bot 取個名字…",
                                    ),
                                    pal.accent,
                                    theme,
                                    false,
                                    move |v| sig.name.set(v),
                                ))
                                .child(styled_input(
                                    cur_desc,
                                    locale.tr(
                                        "What should this Bot focus on?",
                                        "这个 Bot 擅长或负责什么？",
                                        "這個 Bot 擅長或負責什麼？",
                                    ),
                                    pal.accent,
                                    theme,
                                    true,
                                    move |v| sig.description.set(v),
                                ))
                                .child(preset_carousel)
                                .child(color_swatches)
                                .child(custom_json_drawer),
                        )
                        // Behavior & permissions
                        .child(
                            view()
                                .w_full()
                                .p(px(16.0))
                                .rounded(px(16.0))
                                .bg(theme.surface_card)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .gap(px(12.0))
                                .child(section_header(
                                    locale.tr("Style & Autonomy", "风格与权限", "風格與權限"),
                                    theme,
                                ))
                                .child(reply_pills)
                                .child(autonomy_pills)
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            text(locale.tr(
                                                "Delegate coding work to specialized workers",
                                                "将代码任务委派给独立编码 Worker 执行",
                                                "將程式碼任務委派給獨立編碼 Worker 執行",
                                            ))
                                            .text_size(px(12.5))
                                            .text_color(theme.fg_secondary),
                                        )
                                        .child(toggle_switch(
                                            cur_delegate,
                                            pal.accent,
                                            theme,
                                            move || sig.delegate_code.set(!cur_delegate),
                                        )),
                                )
                                .child(projects_section),
                        )
                        .child(view().w_full().flex_row().justify_end().pb(px(16.0)).child(
                            gradient_button(
                                locale.tr("Create Bot", "创建 Bot", "建立 Bot"),
                                Some(icons::sparkles()),
                                pal.grad_from,
                                pal.grad_to,
                                pal.bubble_fg,
                                !can_create,
                                move || {
                                    b_create.send(BotSpaceCommand::CreateBot {
                                        name: name_submit.trim().to_string(),
                                        description: desc_submit.trim().to_string(),
                                        species: cur_species,
                                        custom_silhouette: custom_submit.clone(),
                                        tile_color: cur_color,
                                        reply_style: cur_reply,
                                        autonomy_preset: cur_autonomy,
                                        delegate_code_work: cur_delegate,
                                        allowed_project_ids: projects_submit.clone(),
                                    });
                                    sig.reset();
                                },
                            ),
                        )),
                ),
            ),
        )
}

/// Renders the full-canvas NSH editor for `MEMORY.md`, `SOUL.md`, and Topic Notes.
pub fn render_doc_editor(
    doc: &BotDocEditorSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotDocEditorSignals,
) -> impl IntoElement {
    sig.sync_from(doc);

    let cur_title = sig.title.get();
    let cur_content = sig.content.get();
    let line_count = cur_content
        .lines()
        .count()
        .max(usize::from(!cur_content.is_empty()));
    let byte_count = cur_content.len();
    let is_new_topic = matches!(doc.target, BotDocTarget::NewTopic);

    let b_close = bridge.clone();
    let b_save = bridge.clone();
    let bot_id = doc.bot_id.clone();
    let target = doc.target.clone();
    let title_save = cur_title.clone();
    let content_save = cur_content.clone();
    let can_save = !doc.saving && (!is_new_topic || !cur_title.trim().is_empty());

    let doc_label = match &doc.target {
        BotDocTarget::GlobalMemory => "MEMORY.md".to_string(),
        BotDocTarget::Soul => "SOUL.md".to_string(),
        BotDocTarget::Topic { slug } => format!("memory/{slug}.md"),
        BotDocTarget::NewTopic => locale
            .tr("New Topic Note", "新建主题笔记", "新建主題筆記")
            .to_string(),
    };

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .h(px(62.0))
                .px(px(22.0))
                .bg(theme.glass_header_bg)
                .backdrop_blur(px(18.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(icon_btn(
                            icons::chevron_left(),
                            30.0,
                            16.0,
                            theme.fg_secondary,
                            theme.surface_hover,
                            Some(theme.surface_subtle),
                            move || b_close.send(BotSpaceCommand::CloseDocEditor),
                        ))
                        .child(
                            view()
                                .gap(px(1.0))
                                .child(
                                    text(format!("{} · {doc_label}", doc.bot_name))
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.fg),
                                )
                                .child(
                                    text(format!(
                                        "{line_count}/{} lines · {} / {}",
                                        doc.max_lines,
                                        format_bytes(byte_count as u64),
                                        format_bytes(doc.max_bytes as u64)
                                    ))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(gradient_button(
                    if doc.saving {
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
                            bot_id: bot_id.clone(),
                            target: target.clone(),
                            title: title_save.trim().to_string(),
                            content: content_save.clone(),
                        })
                    },
                )),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .max_w(px(820.0))
                .p(px(22.0))
                .gap(px(12.0))
                .child(when(
                    move || is_new_topic,
                    move || {
                        styled_input(
                            cur_title.clone(),
                            locale.tr(
                                "Topic title (e.g. Architecture Decisions)",
                                "主题标题（如：架构决策）",
                                "主題標題（如：架構決策）",
                            ),
                            theme.primary,
                            theme,
                            false,
                            move |v| sig.title.set(v),
                        )
                    },
                ))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .p(px(14.0))
                        .rounded(px(16.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            input()
                                .w_full()
                                .h_full()
                                .multiline(true)
                                .value(cur_content)
                                .placeholder(locale.tr(
                                    "Write Markdown notes here…",
                                    "在此编写 Markdown 内容…",
                                    "在此編寫 Markdown 內容…",
                                ))
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(13.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| sig.content.set(v.to_string())),
                        ),
                ),
        )
}

/// Renders a floating modal preview for a file inside the Bot's workspace.
pub fn render_file_preview_modal(
    preview: &BotFilePreviewSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let b_close_bg = bridge.clone();
    let b_close_btn = bridge.clone();
    let b_copy = bridge.clone();
    let copy_body = preview.content.clone();

    view()
        .absolute()
        .inset(px(0.0))
        .bg(theme.scrim)
        .items_center()
        .justify_center()
        .p(px(32.0))
        .on_press(move || b_close_bg.send(BotSpaceCommand::CloseFilePreview))
        .child(
            view()
                .w_full()
                .max_w(px(740.0))
                .max_h(percentage(0.82))
                .rounded(px(20.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
                .shadow_xl()
                .overflow_hidden()
                .on_press(|| {})
                .child(
                    view()
                        .w_full()
                        .px(px(18.0))
                        .py(px(14.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    text(preview.name.clone())
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(preview.path.clone())
                                        .text_size(px(11.0))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(pill_button(
                                    locale.tr("Copy", "复制", "複製"),
                                    Some(icons::copy()),
                                    theme.surface_subtle,
                                    theme.surface_hover,
                                    theme.fg_secondary,
                                    Some(theme.border_subtle),
                                    move || {
                                        b_copy.send(BotSpaceCommand::CopyText(copy_body.clone()))
                                    },
                                ))
                                .child(icon_btn(
                                    icons::x_mark(),
                                    28.0,
                                    14.0,
                                    theme.fg_muted,
                                    theme.surface_hover,
                                    None,
                                    move || b_close_btn.send(BotSpaceCommand::CloseFilePreview),
                                )),
                        ),
                )
                .child(
                    scroll().flex_1().min_h(px(0.0)).child(
                        view().w_full().p(px(18.0)).child(
                            text(preview.content.clone())
                                .text_size(px(12.5))
                                .line_height(px(19.0))
                                .text_color(theme.fg_secondary),
                        ),
                    ),
                ),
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
        let days_label = match locale {
            BotSpaceLocale::En => format!("{}d idle", cand.idle_days),
            BotSpaceLocale::ZhCn => format!("已闲置 {} 天", cand.idle_days),
            BotSpaceLocale::ZhTw => format!("已閒置 {} 天", cand.idle_days),
        };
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
                    with_alpha(theme.danger, 0.08)
                } else {
                    theme.surface_subtle
                })
                .border_1()
                .border_color(if is_sel {
                    theme.danger
                } else {
                    theme.border_subtle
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
                .border_1()
                .border_color(theme.border)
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
