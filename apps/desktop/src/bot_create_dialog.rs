//! Modal 30-second New Bot creation dialog for Vibex Desktop.
//!
//! Covers template selection, live layered mascot preview (species, engineering
//! outfit, 10 semantic tile colors), name input, reply style, autonomy preset,
//! execution policy (brain-hands separation default vs direct workspace), and
//! project allow-list selection.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rgba,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use vibex_core::{
    BotAutonomyPreset, BotAvatar, BotAvatarColor, BotAvatarKind, BotExecutionPolicy,
    BotExpressionState, BotMascotSpecies, BotOutfitId, BotReplyStyle, BotTemplateId,
    CreateBotRequest, ProjectId, ProjectRecord,
};
use vibex_ui::{
    BOT_COLOR_PALETTES, bot_autonomy_label_for_locale, bot_execution_policy_label_for_locale,
    bot_outfit_label_for_locale, bot_reply_style_label_for_locale, bot_species_label_for_locale,
    bot_template_label_for_locale,
};

use crate::bot_avatar::{bot_accent_color, bot_tile_color, render_bot_avatar};
use crate::locale::{shared_locale, text, text_filled};

/// Editable draft state for the New Bot flow.
pub struct BotCreateDraft {
    pub template_id: BotTemplateId,
    pub name_input: Entity<InputState>,
    pub species: BotMascotSpecies,
    pub outfit: Option<BotOutfitId>,
    pub tile_color: BotAvatarColor,
    pub reply_style: BotReplyStyle,
    pub autonomy_preset: BotAutonomyPreset,
    pub delegate_code_work: bool,
    pub allowed_project_ids: Vec<ProjectId>,
    pub submitting: bool,
    pub error: Option<String>,
}

impl BotCreateDraft {
    pub fn new(default_project_id: Option<ProjectId>, window: &mut Window, cx: &mut App) -> Self {
        let template_id = BotTemplateId::EngineeringPartner;
        let (default_name, species, outfit, tile_color, reply_style, autonomy_preset) =
            template_defaults(template_id);
        let placeholder = text("Bot name", "Bot 名称", "Bot 名稱");
        let name_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(placeholder);
            input.set_value(default_name, window, cx);
            input
        });
        let allowed_project_ids = default_project_id.into_iter().collect();
        Self {
            template_id,
            name_input,
            species,
            outfit,
            tile_color,
            reply_style,
            autonomy_preset,
            delegate_code_work: true,
            allowed_project_ids,
            submitting: false,
            error: None,
        }
    }

    pub fn apply_template(&mut self, template: BotTemplateId, window: &mut Window, cx: &mut App) {
        let (default_name, species, outfit, tile_color, reply_style, autonomy_preset) =
            template_defaults(template);
        self.template_id = template;
        self.species = species;
        self.outfit = outfit;
        self.tile_color = tile_color;
        self.reply_style = reply_style;
        self.autonomy_preset = autonomy_preset;
        self.name_input.update(cx, |input, cx| {
            input.set_value(default_name, window, cx);
        });
    }

    pub fn avatar(&self) -> BotAvatar {
        BotAvatar {
            kind: BotAvatarKind::Mascot {
                species: self.species,
            },
            outfit: self.outfit,
            tile_color: self.tile_color,
            revision: 1,
        }
    }

    pub fn to_request(&self, cx: &App) -> Result<CreateBotRequest, String> {
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(text(
                "Bot name cannot be empty.",
                "Bot 名称不能为空。",
                "Bot 名稱不能為空。",
            )
            .to_string());
        }
        let execution_policy = if self.delegate_code_work {
            BotExecutionPolicy::DelegateCodeWork
        } else if let Some(project_id) = self.allowed_project_ids.first().cloned() {
            BotExecutionPolicy::DirectInWorkspace { project_id }
        } else {
            return Err(text(
                "Select at least one project for direct workspace mode.",
                "直接工作区模式至少需要选择一个项目。",
                "直接工作區模式至少需要選擇一個專案。",
            )
            .to_string());
        };
        Ok(CreateBotRequest {
            name,
            description: None,
            template_id: Some(self.template_id),
            avatar: Some(self.avatar()),
            reply_style: Some(self.reply_style),
            soul: None,
            default_runtime: None,
            autonomy_preset: Some(self.autonomy_preset),
            execution_policy: Some(execution_policy),
            allowed_project_ids: self.allowed_project_ids.clone(),
            skill_project_ids: self.allowed_project_ids.clone(),
            memory_config: None,
            look_around: None,
        })
    }
}

fn template_defaults(
    template: BotTemplateId,
) -> (
    &'static str,
    BotMascotSpecies,
    Option<BotOutfitId>,
    BotAvatarColor,
    BotReplyStyle,
    BotAutonomyPreset,
) {
    match template {
        BotTemplateId::EngineeringPartner => (
            "Nova",
            BotMascotSpecies::Fox,
            Some(BotOutfitId::Headphones),
            BotAvatarColor::Indigo,
            BotReplyStyle::Concise,
            BotAutonomyPreset::StandardEngineering,
        ),
        BotTemplateId::PrReviewer => (
            "Vega",
            BotMascotSpecies::Owl,
            Some(BotOutfitId::Reviewer),
            BotAvatarColor::Teal,
            BotReplyStyle::BulletPoints,
            BotAutonomyPreset::Cautious,
        ),
        BotTemplateId::BugDetective => (
            "Scout",
            BotMascotSpecies::Otter,
            Some(BotOutfitId::Detective),
            BotAvatarColor::Amber,
            BotReplyStyle::Concise,
            BotAutonomyPreset::StandardEngineering,
        ),
        BotTemplateId::RepoHealthWatcher => (
            "Koda",
            BotMascotSpecies::Bear,
            Some(BotOutfitId::NightShift),
            BotAvatarColor::Emerald,
            BotReplyStyle::BulletPoints,
            BotAutonomyPreset::Cautious,
        ),
        BotTemplateId::ReleaseAssistant => (
            "Pip",
            BotMascotSpecies::Cat,
            Some(BotOutfitId::Release),
            BotAvatarColor::Coral,
            BotReplyStyle::WarmDetailed,
            BotAutonomyPreset::StandardEngineering,
        ),
        BotTemplateId::Custom => (
            "Spark",
            BotMascotSpecies::Robot,
            Some(BotOutfitId::HardHat),
            BotAvatarColor::Slate,
            BotReplyStyle::Concise,
            BotAutonomyPreset::StandardEngineering,
        ),
    }
}

/// Actions emitted by the New Bot creation flow.
#[derive(Clone)]
pub struct BotCreateDialogActions {
    pub on_select_template: Rc<dyn Fn(BotTemplateId, &mut Window, &mut App)>,
    pub on_select_species: Rc<dyn Fn(BotMascotSpecies, &mut Window, &mut App)>,
    pub on_select_outfit: Rc<dyn Fn(Option<BotOutfitId>, &mut Window, &mut App)>,
    pub on_select_color: Rc<dyn Fn(BotAvatarColor, &mut Window, &mut App)>,
    pub on_select_reply_style: Rc<dyn Fn(BotReplyStyle, &mut Window, &mut App)>,
    pub on_select_autonomy: Rc<dyn Fn(BotAutonomyPreset, &mut Window, &mut App)>,
    pub on_set_delegate_code_work: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    pub on_toggle_project: Rc<dyn Fn(ProjectId, &mut Window, &mut App)>,
    pub on_submit: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// Renders the dedicated full-stage New Bot creation page mounted inside the
/// desktop main center column (`center_content`).
pub fn render_bot_create_page(
    draft: &BotCreateDraft,
    projects: &[ProjectRecord],
    actions: BotCreateDialogActions,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
    let bg = cx.theme().background;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;

    let cancel_top = actions.on_cancel.clone();
    let cancel_footer = actions.on_cancel.clone();
    let submit_footer = actions.on_submit.clone();

    let preview_avatar = draft.avatar();
    let bot_accent = bot_accent_color(draft.tile_color);
    let preview_name = {
        let raw = draft.name_input.read(cx).value();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            text("Untitled Bot", "未命名 Bot", "未命名 Bot").to_string()
        } else {
            trimmed.to_string()
        }
    };
    let policy_label = draft_policy_label(draft, locale);
    let controls = build_create_controls(draft, projects, &actions, fg, muted, locale);

    v_flex()
        .id("bot-create-page")
        .size_full()
        .min_w_0()
        .min_h_0()
        .bg(bg)
        // Top navigation bar
        .child(
            h_flex()
                .id("bot-create-page-header")
                .w_full()
                .h(px(44.0))
                .px_5()
                .border_b_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("bot-create-page-back")
                                .xsmall()
                                .ghost()
                                .icon(IconName::ArrowLeft)
                                .label(text("Back", "返回", "返回"))
                                .on_click(move |_, window, cx| (cancel_top)(window, cx)),
                        )
                        .child(div().text_sm().font_semibold().text_color(fg).child(text(
                            "Create Bot",
                            "创建 Bot",
                            "建立 Bot",
                        ))),
                )
                .child(div().text_xs().text_color(muted).child(text(
                    "Persistent home, memory, and worktree workers",
                    "常驻主机、长期记忆与工作树工作代理",
                    "常駐主機、長期記憶與工作樹工作代理",
                ))),
        )
        // Spacious centered scrollable body
        .child(
            div()
                .id("bot-create-page-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_6()
                .py_6()
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(760.0))
                        .mx_auto()
                        .gap_5()
                        // Hero identity preview + template selector
                        .child(
                            h_flex()
                                .w_full()
                                .gap_4()
                                .items_stretch()
                                .child(
                                    v_flex()
                                        .w(px(230.0))
                                        .flex_none()
                                        .p_4()
                                        .rounded(px(10.0))
                                        .bg(secondary.opacity(0.45))
                                        .border_1()
                                        .border_color(border)
                                        .items_center()
                                        .justify_center()
                                        .gap_2p5()
                                        .child(render_bot_avatar(
                                            &preview_avatar,
                                            BotExpressionState::Idle,
                                            64.0,
                                            cx,
                                        ))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(fg)
                                                .truncate()
                                                .child(preview_name),
                                        )
                                        .child(
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded_full()
                                                .bg(bot_accent.opacity(0.14))
                                                .text_color(bot_accent)
                                                .text_xs()
                                                .font_medium()
                                                .child(bot_template_label_for_locale(
                                                    draft.template_id,
                                                    locale,
                                                )),
                                        )
                                        .child(div().text_xs().text_color(muted).child(
                                            text_filled(
                                                "Policy: {policy}",
                                                "策略：{policy}",
                                                "策略：{policy}",
                                                &[("policy", policy_label.to_string())],
                                            ),
                                        )),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .p_4()
                                        .rounded(px(10.0))
                                        .bg(secondary.opacity(0.32))
                                        .border_1()
                                        .border_color(border)
                                        .gap_3()
                                        .child(section_block(
                                            text("Template", "模板", "範本"),
                                            controls.template_row,
                                            muted,
                                        ))
                                        .child(section_block(
                                            text("Name", "名称", "名稱"),
                                            Input::new(&draft.name_input).small(),
                                            muted,
                                        )),
                                ),
                        )
                        // Appearance card
                        .child(
                            v_flex()
                                .w_full()
                                .p_4()
                                .rounded(px(10.0))
                                .bg(secondary.opacity(0.32))
                                .border_1()
                                .border_color(border)
                                .gap_3()
                                .child(div().text_xs().font_semibold().text_color(fg).child(text(
                                    "Appearance",
                                    "外观",
                                    "外觀",
                                )))
                                .child(section_block(
                                    text("Mascot", "形象", "形象"),
                                    controls.species_row,
                                    muted,
                                ))
                                .child(section_block(
                                    text("Outfit", "装扮", "裝扮"),
                                    controls.outfit_row,
                                    muted,
                                ))
                                .child(section_block(
                                    text("Tile color", "底色", "底色"),
                                    controls.swatch_row,
                                    muted,
                                )),
                        )
                        // Behavior & autonomy card
                        .child(
                            v_flex()
                                .w_full()
                                .p_4()
                                .rounded(px(10.0))
                                .bg(secondary.opacity(0.32))
                                .border_1()
                                .border_color(border)
                                .gap_3()
                                .child(div().text_xs().font_semibold().text_color(fg).child(text(
                                    "Behavior & execution",
                                    "行为与执行策略",
                                    "行為與執行策略",
                                )))
                                .child(section_block(
                                    text("Reply style", "回复风格", "回覆風格"),
                                    controls.style_row,
                                    muted,
                                ))
                                .child(section_block(
                                    text("Execution policy", "执行策略", "執行策略"),
                                    controls.policy_row,
                                    muted,
                                ))
                                .child(section_block(
                                    text("Autonomy preset", "自主度预设", "自主度預設"),
                                    controls.autonomy_col,
                                    muted,
                                )),
                        )
                        // Project permissions card
                        .child(
                            v_flex()
                                .w_full()
                                .p_4()
                                .rounded(px(10.0))
                                .bg(secondary.opacity(0.32))
                                .border_1()
                                .border_color(border)
                                .gap_2()
                                .child(section_block(
                                    text("Allowed projects", "授权项目", "授權專案"),
                                    controls.projects_row,
                                    muted,
                                )),
                        )
                        .when_some(draft.error.clone(), |col, err| {
                            col.child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(8.0))
                                    .bg(danger.opacity(0.12))
                                    .border_1()
                                    .border_color(danger.opacity(0.3))
                                    .text_xs()
                                    .text_color(danger)
                                    .child(err),
                            )
                        }),
                ),
        )
        // Sticky bottom action bar
        .child(
            h_flex()
                .w_full()
                .px_6()
                .py_3()
                .border_t_1()
                .border_color(border)
                .bg(bg)
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("bot-create-page-cancel")
                        .small()
                        .ghost()
                        .label(text("Cancel", "取消", "取消"))
                        .on_click(move |_, window, cx| (cancel_footer)(window, cx)),
                )
                .child(
                    Button::new("bot-create-page-submit")
                        .small()
                        .primary()
                        .disabled(draft.submitting)
                        .label(if draft.submitting {
                            text("Creating", "创建中", "建立中")
                        } else {
                            text("Create Bot", "创建 Bot", "建立 Bot")
                        })
                        .on_click(move |_, window, cx| (submit_footer)(window, cx)),
                ),
        )
        .into_any_element()
}

struct BotCreateControls {
    template_row: AnyElement,
    species_row: AnyElement,
    outfit_row: AnyElement,
    swatch_row: AnyElement,
    style_row: AnyElement,
    autonomy_col: AnyElement,
    policy_row: AnyElement,
    projects_row: AnyElement,
}

fn draft_policy_label(draft: &BotCreateDraft, locale: vibex_ui::locale::Locale) -> &'static str {
    if draft.delegate_code_work {
        bot_execution_policy_label_for_locale(BotExecutionPolicy::DelegateCodeWork, locale)
    } else {
        bot_execution_policy_label_for_locale(
            BotExecutionPolicy::DirectInWorkspace {
                project_id: draft
                    .allowed_project_ids
                    .first()
                    .cloned()
                    .unwrap_or_else(ProjectId::new),
            },
            locale,
        )
    }
}

fn build_create_controls(
    draft: &BotCreateDraft,
    projects: &[ProjectRecord],
    actions: &BotCreateDialogActions,
    fg: gpui::Hsla,
    muted: gpui::Hsla,
    locale: vibex_ui::locale::Locale,
) -> BotCreateControls {
    let mut template_row = h_flex().flex_wrap().gap_1p5();
    for template in BotTemplateId::ALL {
        let selected = draft.template_id == template;
        let on_pick = actions.on_select_template.clone();
        template_row = template_row.child(
            Button::new(SharedString::from(format!("bot-tpl-{template:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(bot_template_label_for_locale(template, locale))
                .on_click(move |_, window, cx| (on_pick)(template, window, cx)),
        );
    }

    let mut species_row = h_flex().flex_wrap().gap_1();
    for species in BotMascotSpecies::ALL {
        let selected = draft.species == species;
        let on_pick = actions.on_select_species.clone();
        species_row = species_row.child(
            Button::new(SharedString::from(format!("bot-species-{species:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(bot_species_label_for_locale(species, locale))
                .on_click(move |_, window, cx| (on_pick)(species, window, cx)),
        );
    }

    let mut outfit_row = h_flex().flex_wrap().gap_1();
    let none_selected = draft.outfit.is_none();
    let on_pick_none = actions.on_select_outfit.clone();
    outfit_row = outfit_row.child(
        Button::new("bot-outfit-none")
            .xsmall()
            .when(none_selected, |b| b.primary())
            .when(!none_selected, |b| b.ghost())
            .label(text("None", "无", "無"))
            .on_click(move |_, window, cx| (on_pick_none)(None, window, cx)),
    );
    for outfit in BotOutfitId::ALL {
        let selected = draft.outfit == Some(outfit);
        let on_pick = actions.on_select_outfit.clone();
        outfit_row = outfit_row.child(
            Button::new(SharedString::from(format!("bot-outfit-{outfit:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(bot_outfit_label_for_locale(outfit, locale))
                .on_click(move |_, window, cx| (on_pick)(Some(outfit), window, cx)),
        );
    }

    let mut swatch_row = h_flex().flex_wrap().gap_1p5().items_center();
    for palette in BOT_COLOR_PALETTES {
        let selected = draft.tile_color == palette.color;
        let on_pick = actions.on_select_color.clone();
        let color = palette.color;
        swatch_row = swatch_row.child(
            div()
                .id(SharedString::from(format!("bot-color-{color:?}")))
                .size(px(22.0))
                .rounded_full()
                .bg(bot_tile_color(color))
                .cursor_pointer()
                .border_2()
                .border_color(if selected {
                    fg
                } else {
                    rgba(0x00000000).into()
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    (on_pick)(color, window, cx);
                }),
        );
    }

    let mut style_row = h_flex().flex_wrap().gap_1();
    for style in [
        BotReplyStyle::Concise,
        BotReplyStyle::WarmDetailed,
        BotReplyStyle::BulletPoints,
    ] {
        let selected = draft.reply_style == style;
        let on_pick = actions.on_select_reply_style.clone();
        style_row = style_row.child(
            Button::new(SharedString::from(format!("bot-style-{style:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(bot_reply_style_label_for_locale(style, locale))
                .on_click(move |_, window, cx| (on_pick)(style, window, cx)),
        );
    }

    let mut autonomy_col = v_flex().gap_1();
    for preset in [
        BotAutonomyPreset::Cautious,
        BotAutonomyPreset::StandardEngineering,
        BotAutonomyPreset::HighAutonomy,
    ] {
        let selected = draft.autonomy_preset == preset;
        let on_pick = actions.on_select_autonomy.clone();
        autonomy_col = autonomy_col.child(
            Button::new(SharedString::from(format!("bot-autonomy-{preset:?}")))
                .xsmall()
                .w_full()
                .justify_start()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(bot_autonomy_label_for_locale(preset, locale))
                .on_click(move |_, window, cx| (on_pick)(preset, window, cx)),
        );
    }

    let on_delegate = actions.on_set_delegate_code_work.clone();
    let on_direct = actions.on_set_delegate_code_work.clone();
    let policy_row = h_flex()
        .gap_1p5()
        .child(
            Button::new("bot-policy-delegate")
                .xsmall()
                .when(draft.delegate_code_work, |b| b.primary())
                .when(!draft.delegate_code_work, |b| b.outline())
                .label(text(
                    "Manager + Worktree Workers",
                    "协调者 + 工作树代理",
                    "協調者 + 工作樹代理",
                ))
                .on_click(move |_, window, cx| (on_delegate)(true, window, cx)),
        )
        .child(
            Button::new("bot-policy-direct")
                .xsmall()
                .when(!draft.delegate_code_work, |b| b.primary())
                .when(draft.delegate_code_work, |b| b.outline())
                .label(text(
                    "Direct in Workspace",
                    "工作区直接执行",
                    "工作區直接執行",
                ))
                .on_click(move |_, window, cx| (on_direct)(false, window, cx)),
        );

    let mut projects_row = h_flex().flex_wrap().gap_1();
    if projects.is_empty() {
        projects_row = projects_row.child(div().text_xs().text_color(muted).child(text(
            "No projects yet. You can grant project access later.",
            "暂无项目。你可以稍后再授予项目权限。",
            "暫無專案。你可以稍後再授予專案權限。",
        )));
    } else {
        for project in projects.iter().take(12) {
            let selected = draft.allowed_project_ids.contains(&project.id);
            let on_toggle = actions.on_toggle_project.clone();
            let pid = project.id.clone();
            projects_row = projects_row.child(
                Button::new(SharedString::from(format!(
                    "bot-proj-{}",
                    project.id.as_str()
                )))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(project.name.clone())
                .on_click(move |_, window, cx| (on_toggle)(pid.clone(), window, cx)),
            );
        }
    }

    BotCreateControls {
        template_row: template_row.into_any_element(),
        species_row: species_row.into_any_element(),
        outfit_row: outfit_row.into_any_element(),
        swatch_row: swatch_row.into_any_element(),
        style_row: style_row.into_any_element(),
        autonomy_col: autonomy_col.into_any_element(),
        policy_row: policy_row.into_any_element(),
        projects_row: projects_row.into_any_element(),
    }
}

#[allow(dead_code)]
pub fn render_bot_create_dialog(
    draft: &BotCreateDraft,
    projects: &[ProjectRecord],
    actions: BotCreateDialogActions,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
    let bg = cx.theme().popover;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let accent = cx.theme().accent;
    let danger = cx.theme().danger;

    let cancel_backdrop = actions.on_cancel.clone();
    let cancel_btn = actions.on_cancel.clone();
    let submit_btn = actions.on_submit.clone();

    let preview_avatar = draft.avatar();
    let policy_label = if draft.delegate_code_work {
        bot_execution_policy_label_for_locale(BotExecutionPolicy::DelegateCodeWork, locale)
    } else {
        bot_execution_policy_label_for_locale(
            BotExecutionPolicy::DirectInWorkspace {
                project_id: draft
                    .allowed_project_ids
                    .first()
                    .cloned()
                    .unwrap_or_else(ProjectId::new),
            },
            locale,
        )
    };

    // Template chips
    let mut template_row = h_flex().flex_wrap().gap_1p5();
    for template in BotTemplateId::ALL {
        let selected = draft.template_id == template;
        let on_pick = actions.on_select_template.clone();
        template_row = template_row.child(
            Button::new(SharedString::from(format!("bot-tpl-{template:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(bot_template_label_for_locale(template, locale))
                .on_click(move |_, window, cx| (on_pick)(template, window, cx)),
        );
    }

    // Species chips
    let mut species_row = h_flex().flex_wrap().gap_1();
    for species in BotMascotSpecies::ALL {
        let selected = draft.species == species;
        let on_pick = actions.on_select_species.clone();
        species_row = species_row.child(
            Button::new(SharedString::from(format!("bot-species-{species:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(bot_species_label_for_locale(species, locale))
                .on_click(move |_, window, cx| (on_pick)(species, window, cx)),
        );
    }

    // Outfit chips
    let mut outfit_row = h_flex().flex_wrap().gap_1();
    let none_selected = draft.outfit.is_none();
    let on_pick_none = actions.on_select_outfit.clone();
    outfit_row = outfit_row.child(
        Button::new("bot-outfit-none")
            .xsmall()
            .when(none_selected, |b| b.primary())
            .when(!none_selected, |b| b.ghost())
            .label(text("None", "无", "無"))
            .on_click(move |_, window, cx| (on_pick_none)(None, window, cx)),
    );
    for outfit in BotOutfitId::ALL {
        let selected = draft.outfit == Some(outfit);
        let on_pick = actions.on_select_outfit.clone();
        outfit_row = outfit_row.child(
            Button::new(SharedString::from(format!("bot-outfit-{outfit:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(bot_outfit_label_for_locale(outfit, locale))
                .on_click(move |_, window, cx| (on_pick)(Some(outfit), window, cx)),
        );
    }

    // 10 semantic color swatches
    let mut swatch_row = h_flex().flex_wrap().gap_1p5().items_center();
    for palette in BOT_COLOR_PALETTES {
        let selected = draft.tile_color == palette.color;
        let on_pick = actions.on_select_color.clone();
        let color = palette.color;
        swatch_row = swatch_row.child(
            div()
                .id(SharedString::from(format!("bot-color-{color:?}")))
                .size(px(22.0))
                .rounded_full()
                .bg(bot_tile_color(color))
                .cursor_pointer()
                .border_2()
                .border_color(if selected {
                    fg
                } else {
                    rgba(0x00000000).into()
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    (on_pick)(color, window, cx);
                }),
        );
    }

    // Reply style
    let mut style_row = h_flex().flex_wrap().gap_1();
    for style in [
        BotReplyStyle::Concise,
        BotReplyStyle::WarmDetailed,
        BotReplyStyle::BulletPoints,
    ] {
        let selected = draft.reply_style == style;
        let on_pick = actions.on_select_reply_style.clone();
        style_row = style_row.child(
            Button::new(SharedString::from(format!("bot-style-{style:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(bot_reply_style_label_for_locale(style, locale))
                .on_click(move |_, window, cx| (on_pick)(style, window, cx)),
        );
    }

    // Autonomy preset
    let mut autonomy_col = v_flex().gap_1();
    for preset in [
        BotAutonomyPreset::Cautious,
        BotAutonomyPreset::StandardEngineering,
        BotAutonomyPreset::HighAutonomy,
    ] {
        let selected = draft.autonomy_preset == preset;
        let on_pick = actions.on_select_autonomy.clone();
        autonomy_col = autonomy_col.child(
            Button::new(SharedString::from(format!("bot-autonomy-{preset:?}")))
                .xsmall()
                .w_full()
                .justify_start()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(bot_autonomy_label_for_locale(preset, locale))
                .on_click(move |_, window, cx| (on_pick)(preset, window, cx)),
        );
    }

    // Execution policy toggle
    let on_delegate = actions.on_set_delegate_code_work.clone();
    let on_direct = actions.on_set_delegate_code_work.clone();
    let policy_row = h_flex()
        .gap_1p5()
        .child(
            Button::new("bot-policy-delegate")
                .xsmall()
                .when(draft.delegate_code_work, |b| b.primary())
                .when(!draft.delegate_code_work, |b| b.outline())
                .label(text(
                    "Manager + Worktree Workers",
                    "协调者 + 工作树代理",
                    "協調者 + 工作樹代理",
                ))
                .on_click(move |_, window, cx| (on_delegate)(true, window, cx)),
        )
        .child(
            Button::new("bot-policy-direct")
                .xsmall()
                .when(!draft.delegate_code_work, |b| b.primary())
                .when(draft.delegate_code_work, |b| b.outline())
                .label(text(
                    "Direct in Workspace",
                    "工作区直接执行",
                    "工作區直接執行",
                ))
                .on_click(move |_, window, cx| (on_direct)(false, window, cx)),
        );

    // Allowed projects
    let mut projects_row = h_flex().flex_wrap().gap_1();
    if projects.is_empty() {
        projects_row = projects_row.child(div().text_xs().text_color(muted).child(text(
            "No projects yet. You can grant project access later.",
            "暂无项目。你可以稍后再授予项目权限。",
            "暫無專案。你可以稍後再授予專案權限。",
        )));
    } else {
        for project in projects.iter().take(12) {
            let selected = draft.allowed_project_ids.contains(&project.id);
            let on_toggle = actions.on_toggle_project.clone();
            let pid = project.id.clone();
            projects_row = projects_row.child(
                Button::new(SharedString::from(format!(
                    "bot-proj-{}",
                    project.id.as_str()
                )))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.outline())
                .label(project.name.clone())
                .on_click(move |_, window, cx| (on_toggle)(pid.clone(), window, cx)),
            );
        }
    }

    let modal = v_flex()
        .id("bot-create-dialog-card")
        .w(px(580.0))
        .max_h(px(680.0))
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .shadow_lg()
        .p_4()
        .gap_3()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        // Header with live 48px layered mascot preview
        .child(
            h_flex()
                .items_center()
                .gap_3()
                .child(render_bot_avatar(
                    &preview_avatar,
                    BotExpressionState::Idle,
                    48.0,
                    cx,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_base().font_semibold().text_color(fg).child(text(
                            "Create Bot",
                            "创建 Bot",
                            "建立 Bot",
                        )))
                        .child(div().text_xs().text_color(muted).child(text_filled(
                            "Policy: {policy}",
                            "策略：{policy}",
                            "策略：{policy}",
                            &[("policy", policy_label.to_string())],
                        ))),
                ),
        )
        // Scrollable form body
        .child(
            v_flex()
                .id("bot-create-dialog-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap_3()
                .child(section_block(
                    text("Template", "模板", "範本"),
                    template_row,
                    muted,
                ))
                .child(section_block(
                    text("Name", "名称", "名稱"),
                    Input::new(&draft.name_input).small(),
                    muted,
                ))
                .child(section_block(
                    text("Mascot", "形象", "形象"),
                    species_row,
                    muted,
                ))
                .child(section_block(
                    text("Outfit", "装扮", "裝扮"),
                    outfit_row,
                    muted,
                ))
                .child(section_block(
                    text("Tile color", "底色", "底色"),
                    swatch_row,
                    muted,
                ))
                .child(section_block(
                    text("Reply style", "回复风格", "回覆風格"),
                    style_row,
                    muted,
                ))
                .child(section_block(
                    text("Execution policy", "执行策略", "執行策略"),
                    policy_row,
                    muted,
                ))
                .child(section_block(
                    text("Autonomy preset", "自主度预设", "自主度預設"),
                    autonomy_col,
                    muted,
                ))
                .child(section_block(
                    text("Allowed projects", "授权项目", "授權專案"),
                    projects_row,
                    muted,
                )),
        )
        .when_some(draft.error.clone(), |col, err| {
            col.child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(danger.opacity(0.12))
                    .border_1()
                    .border_color(danger.opacity(0.3))
                    .text_xs()
                    .text_color(danger)
                    .child(err),
            )
        })
        // Footer buttons
        .child(
            h_flex()
                .w_full()
                .pt_2()
                .border_t_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(div().text_xs().text_color(accent).child(text(
                    "Persistent home, memory, and worktree workers",
                    "常驻主机、长期记忆与工作树工作代理",
                    "常駐主機、長期記憶與工作樹工作代理",
                )))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("bot-create-cancel")
                                .small()
                                .ghost()
                                .label(text("Cancel", "取消", "取消"))
                                .on_click(move |_, window, cx| (cancel_btn)(window, cx)),
                        )
                        .child(
                            Button::new("bot-create-submit")
                                .small()
                                .primary()
                                .disabled(draft.submitting)
                                .label(if draft.submitting {
                                    text("Creating", "创建中", "建立中")
                                } else {
                                    text("Create Bot", "创建 Bot", "建立 Bot")
                                })
                                .on_click(move |_, window, cx| (submit_btn)(window, cx)),
                        ),
                ),
        );

    div()
        .id("bot-create-dialog-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000072))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            (cancel_backdrop)(window, cx);
        })
        .child(modal)
        .into_any_element()
}

fn section_block(label: &str, body: impl IntoElement, muted: gpui::Hsla) -> AnyElement {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(muted)
                .child(label.to_string()),
        )
        .child(body)
        .into_any_element()
}
