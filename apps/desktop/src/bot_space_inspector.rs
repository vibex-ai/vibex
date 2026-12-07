//! Dedicated airy 3-tab right inspector for the Vibex Bot Space.
//!
//! Supports two dedicated surfaces:
//! - Direct Bot Inspector (`Details | Library | Computer`) with a centered 64px
//!   circular avatar hero, active coding workers, interactive Routines with
//!   native switches and inline creation, inline profile/settings editing,
//!   `MEMORY.md` / `SOUL.md` / topic notes / file previews, and host/project
//!   permissions.
//! - Multi-Bot Group Room Inspector (`Details | Library | Members`) with a
//!   centered 64px clustered avatar hero, editable room title, lead & sticky
//!   routing controls displaying real Bot names, member Library quick links,
//!   and inline member management.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    switch::Switch,
    v_flex,
};
use vibex_core::{
    BotAutonomyPreset, BotAvatarColor, BotDreamReport, BotExecutionPolicy, BotExpressionState,
    BotId, BotMascotSpecies, BotMemorySnapshot, BotReplyStyle, BotRoomRecord, BotStatusSnapshot,
    ProjectId, ProjectRecord, ScheduledTask, ScheduledTaskId, ScheduledTaskSchedule,
    ScheduledTaskStatus, VibexSessionId,
};
use vibex_ui::{
    BOT_COLOR_PALETTES, bot_autonomy_label_for_locale, bot_reply_style_label_for_locale,
    bot_species_label_for_locale,
};

use crate::bot_avatar::{
    bot_accent_color, bot_tile_color, render_bot_avatar_circle, render_bot_group_avatar,
};
use crate::bot_right_panel::{BotWorkspaceFileEntry, BotWorkspacePreview};
use crate::locale::{shared_locale, text, text_filled};

/// Active tab inside the Direct Bot Space Inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSpaceInspectorTab {
    #[default]
    Details,
    Library,
    Computer,
}

/// Active tab inside the Multi-Bot Group Room Inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotSpaceRoomInspectorTab {
    #[default]
    Details,
    Library,
    Members,
}

/// Schedule presets for inline Bot Routine creation in the Details tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotRoutineSchedulePreset {
    Hourly,
    Every6Hours,
    #[default]
    DailyMorning,
    DailyEvening,
    OnceInOneHour,
}

impl BotRoutineSchedulePreset {
    pub const ALL: [Self; 5] = [
        Self::Hourly,
        Self::Every6Hours,
        Self::DailyMorning,
        Self::DailyEvening,
        Self::OnceInOneHour,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Hourly => text("Hourly", "每小时", "每小時"),
            Self::Every6Hours => text("Every 6h", "每 6 小时", "每 6 小時"),
            Self::DailyMorning => text("Daily 09:00", "每天 09:00", "每天 09:00"),
            Self::DailyEvening => text("Daily 18:00", "每天 18:00", "每天 18:00"),
            Self::OnceInOneHour => text("In 1 hour", "1 小时后", "1 小時後"),
        }
    }

    pub fn to_schedule(&self, now_ms: i64) -> ScheduledTaskSchedule {
        match self {
            Self::Hourly => ScheduledTaskSchedule::Interval(
                vibex_core::ScheduledTaskIntervalSchedule {
                    every_seconds: 3600,
                    start_at_ms: now_ms,
                    end_at_ms: None,
                },
            ),
            Self::Every6Hours => ScheduledTaskSchedule::Interval(
                vibex_core::ScheduledTaskIntervalSchedule {
                    every_seconds: 6 * 3600,
                    start_at_ms: now_ms,
                    end_at_ms: None,
                },
            ),
            Self::DailyMorning => ScheduledTaskSchedule::Daily(
                vibex_core::ScheduledTaskDailySchedule {
                    local_time_minutes: 9 * 60,
                    timezone: "UTC".to_string(),
                    start_at_ms: now_ms,
                    end_at_ms: None,
                },
            ),
            Self::DailyEvening => ScheduledTaskSchedule::Daily(
                vibex_core::ScheduledTaskDailySchedule {
                    local_time_minutes: 18 * 60,
                    timezone: "UTC".to_string(),
                    start_at_ms: now_ms,
                    end_at_ms: None,
                },
            ),
            Self::OnceInOneHour => ScheduledTaskSchedule::OneShot(
                vibex_core::ScheduledTaskOneShotSchedule {
                    run_at_ms: now_ms + 3_600_000,
                },
            ),
        }
    }
}

/// Inline editable profile draft synchronized with the currently selected Bot.
pub struct BotProfileEditDraft {
    pub bot_id: BotId,
    pub name_input: Entity<InputState>,
    pub description_input: Entity<InputState>,
    pub tile_color: BotAvatarColor,
    pub species: BotMascotSpecies,
    pub reply_style: BotReplyStyle,
    pub autonomy_preset: BotAutonomyPreset,
    pub delegate_code_work: bool,
    pub saving: bool,
}

pub struct BotSpaceDirectInspectorProps<'a> {
    pub title_bar_height: f32,
    pub status: &'a BotStatusSnapshot,
    pub tab: BotSpaceInspectorTab,
    pub memory: Option<&'a BotMemorySnapshot>,
    pub dream_report: Option<&'a BotDreamReport>,
    pub routines: &'a [ScheduledTask],
    pub routine_form_open: bool,
    pub routine_title_input: &'a Entity<InputState>,
    pub routine_prompt_input: &'a Entity<TextareaState>,
    pub routine_schedule_preset: BotRoutineSchedulePreset,
    pub profile_draft: Option<&'a BotProfileEditDraft>,
    pub workspace_files: &'a [BotWorkspaceFileEntry],
    pub workspace_preview: Option<&'a BotWorkspacePreview>,
    pub projects: &'a [ProjectRecord],
    pub host_label: &'a str,
    pub host_offline: bool,
    pub export_notice: Option<&'a str>,
    pub copy_notice: Option<&'a str>,
    pub delete_confirm_active: bool,
}

#[derive(Clone)]
pub struct BotSpaceDirectInspectorActions {
    pub on_select_tab: Rc<dyn Fn(BotSpaceInspectorTab, &mut Window, &mut App)>,
    pub on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_export_bundle: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_open_worker_session: Rc<dyn Fn(VibexSessionId, &mut Window, &mut App)>,
    pub on_toggle_routine_form: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_routine_preset: Rc<dyn Fn(BotRoutineSchedulePreset, &mut Window, &mut App)>,
    pub on_create_routine: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_routine_paused: Rc<dyn Fn(BotId, ScheduledTaskId, bool, &mut Window, &mut App)>,
    pub on_delete_routine: Rc<dyn Fn(BotId, ScheduledTaskId, &mut Window, &mut App)>,
    pub on_toggle_look_around: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_select_profile_color: Rc<dyn Fn(BotAvatarColor, &mut Window, &mut App)>,
    pub on_select_profile_species: Rc<dyn Fn(BotMascotSpecies, &mut Window, &mut App)>,
    pub on_select_profile_style: Rc<dyn Fn(BotReplyStyle, &mut Window, &mut App)>,
    pub on_select_profile_autonomy: Rc<dyn Fn(BotAutonomyPreset, &mut Window, &mut App)>,
    pub on_set_profile_delegate: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    pub on_save_profile: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_edit_soul_doc: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_pause: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_request_delete: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_cancel_delete: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_confirm_delete: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_open_global_memory: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_open_topic_memory: Rc<dyn Fn(BotId, String, String, &mut Window, &mut App)>,
    pub on_new_memory_note: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_run_dream: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_refresh_workspace: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_select_workspace_file: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>,
    pub on_copy_home_path: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_toggle_project_access: Rc<dyn Fn(BotId, ProjectId, &mut Window, &mut App)>,
}

pub struct BotSpaceRoomInspectorProps<'a> {
    pub title_bar_height: f32,
    pub room: &'a BotRoomRecord,
    pub all_statuses: &'a [BotStatusSnapshot],
    pub tab: BotSpaceRoomInspectorTab,
    pub title_input: &'a Entity<InputState>,
    pub is_pinned: bool,
    pub delete_confirm_active: bool,
}

#[derive(Clone)]
pub struct BotSpaceRoomInspectorActions {
    pub on_select_tab: Rc<dyn Fn(BotSpaceRoomInspectorTab, &mut Window, &mut App)>,
    pub on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_save_title: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_toggle_pin: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_set_lead_bot: Rc<dyn Fn(String, BotId, &mut Window, &mut App)>,
    pub on_add_member: Rc<dyn Fn(String, BotId, &mut Window, &mut App)>,
    pub on_remove_member: Rc<dyn Fn(String, BotId, &mut Window, &mut App)>,
    pub on_open_bot_library: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_request_delete: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_cancel_delete: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_confirm_delete: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

/// Renders the dedicated right inspector for a single Bot.
pub fn render_bot_space_direct_inspector(
    props: BotSpaceDirectInspectorProps<'_>,
    actions: BotSpaceDirectInspectorActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let secondary = cx.theme().secondary;
    let primary = cx.theme().primary;
    let success = cx.theme().success;
    let warning = cx.theme().warning;

    let bot = &props.status.bot;
    let bot_id = bot.id.clone();

    let (status_dot, status_label) = if props.host_offline {
        (muted, text("Offline", "离线", "離線"))
    } else if bot.paused {
        (warning, text("Paused", "已暂停", "已暫停"))
    } else if !props.status.active_workers.is_empty() {
        (primary, text("Working", "工作中", "工作中"))
    } else if !props.status.needs_you.is_empty() {
        (warning, text("Needs you", "等你确认", "等你確認"))
    } else {
        (success, text("Active", "在线", "在線"))
    };

    let on_export = actions.on_export_bundle.clone();
    let export_bid = bot_id.clone();
    let on_close = actions.on_close.clone();

    let top_bar = h_flex()
        .items_center()
        .justify_end()
        .gap_1()
        .px_3()
        .pt_2()
        .child(
            Button::new("bot-insp-export")
                .ghost()
                .xsmall()
                .icon(IconName::ExternalLink)
                .tooltip(text("Export bundle", "导出迁移包", "匯出遷移包"))
                .on_click(move |_, window, cx| on_export(export_bid.clone(), window, cx)),
        )
        .child(
            Button::new("bot-insp-close")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(text("Close inspector", "关闭侧栏", "關閉側欄"))
                .on_click(move |_, window, cx| on_close(window, cx)),
        );

    let hero = v_flex()
        .items_center()
        .gap_1p5()
        .px_4()
        .pt_1()
        .pb_3()
        .child(render_bot_avatar_circle(
            &bot.avatar,
            props.status.expression,
            64.0,
            cx,
        ))
        .child(
            div()
                .text_base()
                .font_semibold()
                .text_color(fg)
                .max_w_full()
                .truncate()
                .child(bot.name.clone()),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(div().size(px(7.0)).rounded_full().bg(status_dot))
                .child(div().text_xs().text_color(muted).child(status_label)),
        )
        .when_some(
            props.export_notice.or(props.copy_notice),
            |this, notice| {
                this.child(
                    div()
                        .mt_1()
                        .px_2p5()
                        .py_1()
                        .rounded(px(8.0))
                        .bg(secondary)
                        .border_1()
                        .border_color(border.opacity(0.6))
                        .text_size(px(11.0))
                        .text_color(fg)
                        .child(notice.to_string()),
                )
            },
        );

    let tabs = h_flex()
        .mx_3()
        .mb_3()
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(secondary)
        .gap_1()
        .child(render_direct_tab_pill(
            "bot-insp-tab-details",
            text("Details", "详情", "詳情"),
            props.tab == BotSpaceInspectorTab::Details,
            actions.on_select_tab.clone(),
            BotSpaceInspectorTab::Details,
            cx,
        ))
        .child(render_direct_tab_pill(
            "bot-insp-tab-library",
            text("Library", "资料库", "資料庫"),
            props.tab == BotSpaceInspectorTab::Library,
            actions.on_select_tab.clone(),
            BotSpaceInspectorTab::Library,
            cx,
        ))
        .child(render_direct_tab_pill(
            "bot-insp-tab-computer",
            text("Computer", "主机", "主機"),
            props.tab == BotSpaceInspectorTab::Computer,
            actions.on_select_tab.clone(),
            BotSpaceInspectorTab::Computer,
            cx,
        ));

    let body = match props.tab {
        BotSpaceInspectorTab::Details => render_direct_details_tab(&props, &actions, cx),
        BotSpaceInspectorTab::Library => render_direct_library_tab(&props, &actions, cx),
        BotSpaceInspectorTab::Computer => render_direct_computer_tab(&props, &actions, cx),
    };

    v_flex()
        .w(px(320.0))
        .h_full()
        .flex_none()
        .bg(bg)
        .border_l_1()
        .border_color(border.opacity(0.7))
        .pt(px(props.title_bar_height))
        .child(top_bar)
        .child(hero)
        .child(tabs)
        .child(
            div()
                .id("bot-space-direct-inspector-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_3()
                .pb_4()
                .child(body),
        )
        .into_any_element()
}

fn render_direct_tab_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_select: Rc<dyn Fn(BotSpaceInspectorTab, &mut Window, &mut App)>,
    tab: BotSpaceInspectorTab,
    cx: &App,
) -> AnyElement {
    let active_bg = cx.theme().background;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;

    h_flex()
        .id(id)
        .flex_1()
        .justify_center()
        .items_center()
        .py(px(5.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_xs()
        .when(active, |s| {
            s.bg(active_bg)
                .text_color(fg)
                .font_medium()
                .border_1()
                .border_color(border.opacity(0.5))
        })
        .when(!active, |s| {
            s.text_color(muted).hover(|h| h.text_color(fg))
        })
        .on_click(move |_, window, cx| on_select(tab, window, cx))
        .child(label)
        .into_any_element()
}

fn render_direct_details_tab(
    props: &BotSpaceDirectInspectorProps<'_>,
    actions: &BotSpaceDirectInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let primary = cx.theme().primary;
    let danger = cx.theme().danger;
    let locale = shared_locale();

    let bot = &props.status.bot;
    let bot_id = bot.id.clone();

    // 1. Coding (active workers)
    let mut coding_section = v_flex()
        .gap_1p5()
        .child(section_label(text("Coding", "编码任务", "編碼任務"), cx));
    if props.status.active_workers.is_empty() {
        coding_section = coding_section.child(
            div()
                .px_3()
                .py_2()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .text_xs()
                .text_color(muted)
                .child(text(
                    "No active coding tasks",
                    "当前无进行中的编码任务",
                    "目前無進行中的編碼任務",
                )),
        );
    } else {
        for worker in &props.status.active_workers {
            let sid = worker.child_session_id.clone();
            let on_open = actions.on_open_worker_session.clone();
            let subtitle = if !worker.status.trim().is_empty() {
                worker.status.clone()
            } else {
                text("Worktree session", "工作树会话", "工作樹會話").to_string()
            };
            coding_section = coding_section.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "bot-insp-worker-{}",
                        worker.delegation_id
                    )))
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(px(10.0))
                    .bg(secondary)
                    .border_1()
                    .border_color(border.opacity(0.55))
                    .when_some(sid, |el, session_id| {
                        el.cursor_pointer()
                            .hover(|s| s.border_color(primary.opacity(0.45)))
                            .on_click(move |_, window, cx| on_open(session_id.clone(), window, cx))
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(fg)
                                    .truncate()
                                    .child(worker.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(muted)
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        Icon::new(IconName::ArrowRight)
                            .size(px(13.0))
                            .text_color(muted),
                    ),
            );
        }
    }

    // 2. Routines
    let on_toggle_form = actions.on_toggle_routine_form.clone();
    let mut routines_section = v_flex().gap_1p5().child(
        h_flex()
            .items_center()
            .justify_between()
            .child(section_label(text("Routines", "例行任务", "例行任務"), cx))
            .child(
                Button::new("bot-insp-add-routine-toggle")
                    .ghost()
                    .xsmall()
                    .icon(if props.routine_form_open {
                        IconName::Close
                    } else {
                        IconName::Plus
                    })
                    .label(if props.routine_form_open {
                        text("Cancel", "取消", "取消")
                    } else {
                        text("Add", "添加", "新增")
                    })
                    .on_click(move |_, window, cx| on_toggle_form(window, cx)),
            ),
    );

    if props.routine_form_open {
        let on_create = actions.on_create_routine.clone();
        let create_bid = bot_id.clone();
        let mut preset_pills = h_flex().flex_wrap().gap_1();
        for preset in BotRoutineSchedulePreset::ALL {
            let selected = props.routine_schedule_preset == preset;
            let on_preset = actions.on_select_routine_preset.clone();
            preset_pills = preset_pills.child(
                div()
                    .id(SharedString::from(format!("routine-preset-{preset:?}")))
                    .px_2()
                    .py(px(3.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(selected, |s| {
                        s.bg(primary.opacity(0.15))
                            .text_color(primary)
                            .font_medium()
                            .border_1()
                            .border_color(primary.opacity(0.35))
                    })
                    .when(!selected, |s| {
                        s.bg(cx.theme().background)
                            .text_color(muted)
                            .border_1()
                            .border_color(border.opacity(0.6))
                    })
                    .on_click(move |_, window, cx| on_preset(preset, window, cx))
                    .child(preset.label()),
            );
        }

        routines_section = routines_section.child(
            v_flex()
                .gap_2()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.75))
                .border_1()
                .border_color(border.opacity(0.6))
                .child(Input::new(props.routine_title_input).small())
                .child(Textarea::new(props.routine_prompt_input).small())
                .child(preset_pills)
                .child(
                    h_flex().justify_end().child(
                        Button::new("bot-insp-create-routine-submit")
                            .primary()
                            .xsmall()
                            .label(text("Create routine", "创建例行任务", "建立例行任務"))
                            .on_click(move |_, window, cx| {
                                on_create(create_bid.clone(), window, cx)
                            }),
                    ),
                ),
        );
    }

    for routine in props.routines {
        let is_active = routine.status == ScheduledTaskStatus::Active;
        let on_toggle = actions.on_toggle_routine_paused.clone();
        let on_delete = actions.on_delete_routine.clone();
        let bid_t = bot_id.clone();
        let bid_d = bot_id.clone();
        let tid_t = routine.id.clone();
        let tid_d = routine.id.clone();

        routines_section = routines_section.child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_2()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.6))
                .border_1()
                .border_color(border.opacity(0.5))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(fg)
                                .truncate()
                                .child(routine.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(muted)
                                .truncate()
                                .child(format_schedule_short(&routine.schedule)),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Switch::new(SharedString::from(format!(
                                "bot-routine-switch-{}",
                                routine.id.as_str()
                            )))
                            .small()
                            .checked(is_active)
                            .on_click(move |checked: &bool, window, cx| {
                                on_toggle(bid_t.clone(), tid_t.clone(), !*checked, window, cx);
                            }),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "bot-routine-del-{}",
                                routine.id.as_str()
                            )))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip(text("Delete routine", "删除例行任务", "刪除例行任務"))
                            .on_click(move |_, window, cx| {
                                on_delete(bid_d.clone(), tid_d.clone(), window, cx);
                            }),
                        ),
                ),
        );
    }

    // Built-in Look around switch
    let on_look = actions.on_toggle_look_around.clone();
    let look_bid = bot_id.clone();
    routines_section = routines_section.child(
        h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2p5()
            .py_2()
            .rounded(px(10.0))
            .bg(secondary.opacity(0.45))
            .border_1()
            .border_color(border.opacity(0.45))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(fg)
                            .child(text("Look around", "主动巡检", "主動巡檢")),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(muted)
                            .child(text(
                                "Read-only check-ins on authorized projects",
                                "定期只读巡检已授权项目",
                                "定期唯讀巡檢已授權專案",
                            )),
                    ),
            )
            .child(
                Switch::new("bot-insp-look-around-switch")
                    .small()
                    .checked(bot.look_around.enabled)
                    .on_click(move |checked: &bool, window, cx| {
                        on_look(look_bid.clone(), *checked, window, cx);
                    }),
            ),
    );

    // 3. Profile & Settings
    let mut profile_section = v_flex()
        .gap_2()
        .child(section_label(text("Profile", "资料与设定", "資料與設定"), cx));

    if let Some(draft) = props.profile_draft {
        let mut color_row = h_flex().flex_wrap().gap_1p5();
        for pal in BOT_COLOR_PALETTES {
            let selected = draft.tile_color == pal.color;
            let on_col = actions.on_select_profile_color.clone();
            let col = pal.color;
            color_row = color_row.child(
                div()
                    .id(SharedString::from(format!("bot-prof-color-{col:?}")))
                    .size(px(18.0))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(bot_tile_color(col))
                    .when(selected, |s| s.border_2().border_color(fg))
                    .when(!selected, |s| s.border_1().border_color(border))
                    .on_click(move |_, window, cx| on_col(col, window, cx)),
            );
        }

        let mut species_row = h_flex().flex_wrap().gap_1();
        for sp in BotMascotSpecies::ALL {
            let selected = draft.species == sp;
            let on_sp = actions.on_select_profile_species.clone();
            species_row = species_row.child(render_compact_choice_pill(
                SharedString::from(format!("bot-prof-sp-{sp:?}")),
                bot_species_label_for_locale(sp, locale),
                selected,
                move |window, cx| on_sp(sp, window, cx),
                cx,
            ));
        }

        let mut style_row = h_flex().flex_wrap().gap_1();
        for st in [
            BotReplyStyle::Concise,
            BotReplyStyle::WarmDetailed,
            BotReplyStyle::BulletPoints,
        ] {
            let selected = draft.reply_style == st;
            let on_st = actions.on_select_profile_style.clone();
            style_row = style_row.child(render_compact_choice_pill(
                SharedString::from(format!("bot-prof-style-{st:?}")),
                bot_reply_style_label_for_locale(st, locale),
                selected,
                move |window, cx| on_st(st, window, cx),
                cx,
            ));
        }

        let mut autonomy_row = h_flex().flex_wrap().gap_1();
        for au in [
            BotAutonomyPreset::Cautious,
            BotAutonomyPreset::StandardEngineering,
            BotAutonomyPreset::HighAutonomy,
        ] {
            let selected = draft.autonomy_preset == au;
            let on_au = actions.on_select_profile_autonomy.clone();
            autonomy_row = autonomy_row.child(render_compact_choice_pill(
                SharedString::from(format!("bot-prof-aut-{au:?}")),
                bot_autonomy_label_for_locale(au, locale),
                selected,
                move |window, cx| on_au(au, window, cx),
                cx,
            ));
        }

        let on_del_true = actions.on_set_profile_delegate.clone();
        let on_del_false = actions.on_set_profile_delegate.clone();
        let policy_row = h_flex()
            .gap_1()
            .child(render_compact_choice_pill(
                "bot-prof-pol-delegate".into(),
                text("Delegate code", "派发编码代理", "派發編碼代理"),
                draft.delegate_code_work,
                move |window, cx| on_del_true(true, window, cx),
                cx,
            ))
            .child(render_compact_choice_pill(
                "bot-prof-pol-direct".into(),
                text("Direct workspace", "直连工作区", "直連工作區"),
                !draft.delegate_code_work,
                move |window, cx| on_del_false(false, window, cx),
                cx,
            ));

        let on_save = actions.on_save_profile.clone();
        let save_bid = bot_id.clone();
        let on_soul = actions.on_edit_soul_doc.clone();
        let soul_bid = bot_id.clone();

        profile_section = profile_section.child(
            v_flex()
                .gap_2()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .border_1()
                .border_color(border.opacity(0.55))
                .child(field_caption(text("Name", "名称", "名稱"), cx))
                .child(Input::new(&draft.name_input).small())
                .child(field_caption(text("Role / Bio", "简介", "簡介"), cx))
                .child(Input::new(&draft.description_input).small())
                .child(field_caption(text("Color", "主题色", "主題色"), cx))
                .child(color_row)
                .child(field_caption(text("Avatar", "形象", "形象"), cx))
                .child(species_row)
                .child(field_caption(text("Reply style", "回复风格", "回覆風格"), cx))
                .child(style_row)
                .child(field_caption(text("Autonomy", "自主程度", "自主程度"), cx))
                .child(autonomy_row)
                .child(field_caption(text("Code execution", "代码执行", "程式碼執行"), cx))
                .child(policy_row)
                .child(
                    h_flex()
                        .pt_1()
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            Button::new("bot-insp-edit-soul")
                                .outline()
                                .xsmall()
                                .icon(IconName::FileText)
                                .label("SOUL.md")
                                .on_click(move |_, window, cx| {
                                    on_soul(soul_bid.clone(), window, cx)
                                }),
                        )
                        .child(
                            Button::new("bot-insp-save-profile")
                                .primary()
                                .xsmall()
                                .disabled(draft.saving)
                                .label(text("Save", "保存", "儲存"))
                                .on_click(move |_, window, cx| {
                                    on_save(save_bid.clone(), window, cx)
                                }),
                        ),
                ),
        );
    }

    // 4. Lifecycle (Pause/Resume + 2-step Delete)
    let on_pause = actions.on_toggle_pause.clone();
    let pause_bid = bot_id.clone();
    let target_paused = !bot.paused;

    let lifecycle = if props.delete_confirm_active {
        let on_cancel = actions.on_cancel_delete.clone();
        let on_confirm = actions.on_confirm_delete.clone();
        let del_bid = bot_id.clone();
        v_flex()
            .gap_1p5()
            .p_2p5()
            .rounded(px(10.0))
            .bg(danger.opacity(0.08))
            .border_1()
            .border_color(danger.opacity(0.35))
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(danger)
                    .child(text_filled(
                        "Delete \"{name}\"?",
                        "确定删除“{name}”？",
                        "確定刪除「{name}」？",
                        &[("name", bot.name.clone())],
                    )),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_1p5()
                    .child(
                        Button::new("bot-insp-del-cancel")
                            .ghost()
                            .xsmall()
                            .label(text("Cancel", "取消", "取消"))
                            .on_click(move |_, window, cx| on_cancel(window, cx)),
                    )
                    .child(
                        Button::new("bot-insp-del-confirm")
                            .danger()
                            .xsmall()
                            .label(text("Delete", "删除", "刪除"))
                            .on_click(move |_, window, cx| {
                                on_confirm(del_bid.clone(), window, cx)
                            }),
                    ),
            )
    } else {
        let on_req_del = actions.on_request_delete.clone();
        let del_bid = bot_id.clone();
        h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_1()
            .child(
                Button::new("bot-insp-toggle-pause")
                    .outline()
                    .xsmall()
                    .icon(if bot.paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    })
                    .label(if bot.paused {
                        text("Resume", "恢复运行", "恢復執行")
                    } else {
                        text("Pause", "暂停", "暫停")
                    })
                    .on_click(move |_, window, cx| {
                        on_pause(pause_bid.clone(), target_paused, window, cx)
                    }),
            )
            .child(
                Button::new("bot-insp-request-delete")
                    .ghost()
                    .xsmall()
                    .label(text("Delete Bot", "删除 Bot", "刪除 Bot"))
                    .on_click(move |_, window, cx| on_req_del(del_bid.clone(), window, cx)),
            )
    };

    v_flex()
        .gap_4()
        .child(coding_section)
        .child(routines_section)
        .child(profile_section)
        .child(lifecycle)
        .into_any_element()
}

fn render_direct_library_tab(
    props: &BotSpaceDirectInspectorProps<'_>,
    actions: &BotSpaceDirectInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let primary = cx.theme().primary;

    let bot_id = props.status.bot.id.clone();
    let on_mem = actions.on_open_global_memory.clone();
    let mem_bid = bot_id.clone();
    let on_soul = actions.on_edit_soul_doc.clone();
    let soul_bid = bot_id.clone();

    let (line_count, max_lines, byte_count, max_bytes) = props
        .memory
        .map(|m| {
            (
                m.global_lines,
                m.global_max_lines.max(1),
                m.global_bytes,
                m.global_max_bytes.max(1),
            )
        })
        .unwrap_or((0, 200, 0, vibex_core::BOT_MEMORY_MAX_BYTES));
    let ratio = ((line_count as f32 / max_lines as f32).max(byte_count as f32 / max_bytes as f32))
        .clamp(0.0, 1.0);

    let core_docs = v_flex()
        .gap_1p5()
        .child(section_label(text("Core Memory", "核心记忆", "核心記憶"), cx))
        .child(
            v_flex()
                .gap_1p5()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.6))
                .border_1()
                .border_color(border.opacity(0.55))
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(Icon::new(IconName::BookOpen).size(px(13.0)).text_color(primary))
                                .child(div().text_xs().font_medium().text_color(fg).child("MEMORY.md")),
                        )
                        .child(
                            Button::new("bot-lib-edit-memory")
                                .ghost()
                                .xsmall()
                                .label(text("Edit", "编辑", "編輯"))
                                .on_click(move |_, window, cx| on_mem(mem_bid.clone(), window, cx)),
                        ),
                )
                .child(
                    div()
                        .h(px(4.0))
                        .w_full()
                        .rounded_full()
                        .bg(border.opacity(0.5))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(ratio))
                                .rounded_full()
                                .bg(primary),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(muted)
                        .child(format!(
                            "{line_count}/{max_lines} lines · {:.1}/{:.0} KB",
                            byte_count as f64 / 1024.0,
                            max_bytes as f64 / 1024.0
                        )),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.6))
                .border_1()
                .border_color(border.opacity(0.55))
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(Icon::new(IconName::FileText).size(px(13.0)).text_color(muted))
                                .child(div().text_xs().font_medium().text_color(fg).child("SOUL.md")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(muted)
                                .child(text(
                                    "Persona, tone, and operating rules",
                                    "人设、语气与工作准则",
                                    "人設、語氣與工作準則",
                                )),
                        ),
                )
                .child(
                    Button::new("bot-lib-edit-soul")
                        .ghost()
                        .xsmall()
                        .label(text("Edit", "编辑", "編輯"))
                        .on_click(move |_, window, cx| on_soul(soul_bid.clone(), window, cx)),
                ),
        );

    // Topic notes
    let on_new_note = actions.on_new_memory_note.clone();
    let note_bid = bot_id.clone();
    let mut topics_section = v_flex().gap_1p5().child(
        h_flex()
            .items_center()
            .justify_between()
            .child(section_label(text("Topic Notes", "主题笔记", "主題筆記"), cx))
            .child(
                Button::new("bot-lib-new-note")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .label(text("New", "新建", "新增"))
                    .on_click(move |_, window, cx| on_new_note(note_bid.clone(), window, cx)),
            ),
    );
    let topics = props
        .memory
        .map(|m| m.topic_files.as_slice())
        .unwrap_or(&[]);
    if topics.is_empty() {
        topics_section = topics_section.child(
            div()
                .px_3()
                .py_2()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.45))
                .text_xs()
                .text_color(muted)
                .child(text(
                    "No topic notes yet",
                    "暂无主题笔记",
                    "暫無主題筆記",
                )),
        );
    } else {
        for topic in topics {
            let on_topic = actions.on_open_topic_memory.clone();
            let bid = bot_id.clone();
            let slug = topic.slug.clone();
            let title = topic.title.clone();
            topics_section = topics_section.child(
                h_flex()
                    .id(SharedString::from(format!("bot-lib-topic-{}", topic.slug)))
                    .items_center()
                    .justify_between()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(secondary))
                    .on_click(move |_, window, cx| {
                        on_topic(bid.clone(), slug.clone(), title.clone(), window, cx)
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(fg)
                            .truncate()
                            .child(topic.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(muted)
                            .child(format!("{}L", topic.lines)),
                    ),
            );
        }
    }

    // Maintenance (DREAM distillation)
    let on_dream_preview = actions.on_run_dream.clone();
    let on_dream_apply = actions.on_run_dream.clone();
    let d_bid1 = bot_id.clone();
    let d_bid2 = bot_id.clone();
    let mut maintenance = v_flex()
        .gap_1p5()
        .child(section_label(text("Maintenance", "记忆维护", "記憶維護"), cx))
        .child(
            h_flex()
                .gap_1p5()
                .child(
                    Button::new("bot-lib-dream-preview")
                        .outline()
                        .xsmall()
                        .label(text("Run DREAM", "执行 DREAM", "執行 DREAM"))
                        .on_click(move |_, window, cx| {
                            on_dream_preview(d_bid1.clone(), false, window, cx)
                        }),
                )
                .when(
                    props
                        .dream_report
                        .is_some_and(|r| !r.candidates.is_empty()),
                    |this| {
                        this.child(
                            Button::new("bot-lib-dream-apply")
                                .primary()
                                .xsmall()
                                .label(text("Apply distilled", "写入提炼结果", "寫入提煉結果"))
                                .on_click(move |_, window, cx| {
                                    on_dream_apply(d_bid2.clone(), true, window, cx)
                                }),
                        )
                    },
                ),
        );
    if let Some(report) = props.dream_report {
        maintenance = maintenance.child(
            div()
                .px_2p5()
                .py_1p5()
                .rounded(px(8.0))
                .bg(secondary.opacity(0.6))
                .text_size(px(11.0))
                .text_color(muted)
                .child(text_filled(
                    "Scanned {sessions} sessions · {count} candidate(s)",
                    "已扫描 {sessions} 个会话 · {count} 条候选记忆",
                    "已掃描 {sessions} 個會話 · {count} 條候選記憶",
                    &[
                        ("sessions", report.scanned_session_count.to_string()),
                        ("count", report.candidates.len().to_string()),
                    ],
                )),
        );
    }

    v_flex()
        .gap_4()
        .child(core_docs)
        .child(topics_section)
        .child(maintenance)
        .into_any_element()
}

fn render_direct_computer_tab(
    props: &BotSpaceDirectInspectorProps<'_>,
    actions: &BotSpaceDirectInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let primary = cx.theme().primary;
    let success = cx.theme().success;
    let warning = cx.theme().warning;

    let bot = &props.status.bot;
    let bot_id = bot.id.clone();

    // 1. Machine status
    let machine_card = h_flex()
        .items_center()
        .gap_2()
        .p_2p5()
        .rounded(px(10.0))
        .bg(secondary.opacity(0.6))
        .border_1()
        .border_color(border.opacity(0.55))
        .child(
            div()
                .size(px(8.0))
                .rounded_full()
                .bg(if props.host_offline { warning } else { success }),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(fg)
                        .truncate()
                        .child(props.host_label.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(muted)
                        .child(if props.host_offline {
                            text("Host disconnected", "主机已断开", "主機已斷開")
                        } else {
                            text("Host online", "主机在线", "主機在線")
                        }),
                ),
        );

    // 2. Home Directory
    let home_dir = props
        .memory
        .map(|m| m.home_dir.clone())
        .unwrap_or_default();
    let on_copy = actions.on_copy_home_path.clone();
    let copy_path = home_dir.clone();
    let home_section = v_flex()
        .gap_1p5()
        .child(section_label(text("Home Folder", "Bot 主目录", "Bot 主目錄"), cx))
        .child(
            v_flex()
                .gap_1p5()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .border_1()
                .border_color(border.opacity(0.55))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(muted)
                        .child(if home_dir.is_empty() {
                            "—".to_string()
                        } else {
                            home_dir.clone()
                        }),
                )
                .when(!home_dir.is_empty(), |this| {
                    this.child(
                        h_flex().justify_end().child(
                            Button::new("bot-comp-copy-home")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Copy)
                                .label(text("Copy path", "复制路径", "複製路徑"))
                                .on_click(move |_, window, cx| {
                                    on_copy(copy_path.clone(), window, cx)
                                }),
                        ),
                    )
                }),
        );

    // 3. Authorized Projects
    let mut projects_section = v_flex()
        .gap_1p5()
        .child(section_label(text("Authorized Projects", "已授权项目", "已授權專案"), cx));
    if props.projects.is_empty() {
        projects_section = projects_section.child(
            div()
                .px_3()
                .py_2()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.45))
                .text_xs()
                .text_color(muted)
                .child(text("No local projects", "暂无本地项目", "暫無本機專案")),
        );
    } else {
        let mut pills = h_flex().flex_wrap().gap_1p5();
        for project in props.projects {
            let allowed = bot.allowed_project_ids.contains(&project.id);
            let on_toggle = actions.on_toggle_project_access.clone();
            let bid = bot_id.clone();
            let pid = project.id.clone();
            pills = pills.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "bot-comp-proj-{}",
                        project.id.as_str()
                    )))
                    .items_center()
                    .gap_1()
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .text_xs()
                    .when(allowed, |s| {
                        s.bg(primary.opacity(0.14))
                            .text_color(primary)
                            .font_medium()
                            .border_1()
                            .border_color(primary.opacity(0.35))
                    })
                    .when(!allowed, |s| {
                        s.bg(secondary.opacity(0.55))
                            .text_color(muted)
                            .border_1()
                            .border_color(border.opacity(0.55))
                    })
                    .on_click(move |_, window, cx| on_toggle(bid.clone(), pid.clone(), window, cx))
                    .child(Icon::new(if allowed { IconName::Check } else { IconName::Folder }).size(px(12.0)))
                    .child(project.name.clone()),
            );
        }
        projects_section = projects_section.child(pills);
    }

    // 4. Workspace Files
    let on_refresh = actions.on_refresh_workspace.clone();
    let ref_bid = bot_id.clone();
    let mut files_section = v_flex().gap_1p5().child(
        h_flex()
            .items_center()
            .justify_between()
            .child(section_label(text("Files", "主目录文件", "主目錄檔案"), cx))
            .child(
                Button::new("bot-comp-refresh-files")
                    .ghost()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .tooltip(text("Refresh files", "刷新文件列表", "重新整理檔案列表"))
                    .on_click(move |_, window, cx| on_refresh(ref_bid.clone(), window, cx)),
            ),
    );
    if props.workspace_files.is_empty() {
        files_section = files_section.child(
            div()
                .px_3()
                .py_2()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.45))
                .text_xs()
                .text_color(muted)
                .child(text("No files found", "目录为空", "目錄為空")),
        );
    } else {
        let mut list = v_flex().gap_0p5();
        for entry in props.workspace_files.iter().take(40) {
            let selected = props
                .workspace_preview
                .is_some_and(|p| p.relative_path == entry.relative_path);
            let on_sel = actions.on_select_workspace_file.clone();
            let rel = entry.relative_path.clone();
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "bot-comp-file-{}",
                        entry.relative_path
                    )))
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(selected, |s| s.bg(secondary))
                    .when(!selected, |s| s.hover(|h| h.bg(secondary.opacity(0.6))))
                    .on_click(move |_, window, cx| {
                        on_sel(if selected { None } else { Some(rel.clone()) }, window, cx)
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(Icon::new(IconName::File).size(px(12.0)).text_color(muted))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(fg)
                                    .truncate()
                                    .child(entry.relative_path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(muted)
                            .child(format_bytes_compact(entry.bytes)),
                    ),
            );
        }
        files_section = files_section.child(list);
    }

    if let Some(preview) = props.workspace_preview {
        files_section = files_section.child(
            v_flex()
                .gap_1()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.75))
                .border_1()
                .border_color(border.opacity(0.6))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(fg)
                        .truncate()
                        .child(preview.relative_path.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(muted)
                        .max_h(px(220.0))
                        .overflow_hidden()
                        .child(if preview.is_binary {
                            text("Binary file preview unavailable", "无法预览二进制文件", "無法預覽二進位檔案")
                                .to_string()
                        } else {
                            preview.content.clone()
                        }),
                ),
        );
    }

    v_flex()
        .gap_4()
        .child(machine_card)
        .child(home_section)
        .child(projects_section)
        .child(files_section)
        .into_any_element()
}

/// Renders the dedicated right inspector for a Multi-Bot Group Room.
pub fn render_bot_space_room_inspector(
    props: BotSpaceRoomInspectorProps<'_>,
    actions: BotSpaceRoomInspectorActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let secondary = cx.theme().secondary;

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> = props
        .all_statuses
        .iter()
        .map(|s| (&s.bot.id, s))
        .collect();
    let member_avatars: Vec<(vibex_core::BotAvatar, BotExpressionState)> = props
        .room
        .member_bot_ids
        .iter()
        .filter_map(|id| {
            status_by_id
                .get(id)
                .map(|s| (s.bot.avatar.clone(), s.expression))
        })
        .collect();

    let on_close = actions.on_close.clone();
    let top_bar = h_flex()
        .items_center()
        .justify_end()
        .px_3()
        .pt_2()
        .child(
            Button::new("bot-room-insp-close")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(text("Close inspector", "关闭侧栏", "關閉側欄"))
                .on_click(move |_, window, cx| on_close(window, cx)),
        );

    let hero = v_flex()
        .items_center()
        .gap_1p5()
        .px_4()
        .pt_1()
        .pb_3()
        .child(render_bot_group_avatar(&member_avatars, 64.0, cx))
        .child(
            div()
                .text_base()
                .font_semibold()
                .text_color(fg)
                .max_w_full()
                .truncate()
                .child(props.room.title.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(text_filled(
                    "{count} bots",
                    "{count} 个 Bot",
                    "{count} 個 Bot",
                    &[("count", props.room.member_bot_ids.len().to_string())],
                )),
        );

    let tabs = h_flex()
        .mx_3()
        .mb_3()
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(secondary)
        .gap_1()
        .child(render_room_tab_pill(
            "bot-room-tab-details",
            text("Details", "详情", "詳情"),
            props.tab == BotSpaceRoomInspectorTab::Details,
            actions.on_select_tab.clone(),
            BotSpaceRoomInspectorTab::Details,
            cx,
        ))
        .child(render_room_tab_pill(
            "bot-room-tab-library",
            text("Library", "资料库", "資料庫"),
            props.tab == BotSpaceRoomInspectorTab::Library,
            actions.on_select_tab.clone(),
            BotSpaceRoomInspectorTab::Library,
            cx,
        ))
        .child(render_room_tab_pill(
            "bot-room-tab-members",
            text("Members", "成员", "成員"),
            props.tab == BotSpaceRoomInspectorTab::Members,
            actions.on_select_tab.clone(),
            BotSpaceRoomInspectorTab::Members,
            cx,
        ));

    let body = match props.tab {
        BotSpaceRoomInspectorTab::Details => {
            render_room_details_tab(&props, &status_by_id, &actions, cx)
        }
        BotSpaceRoomInspectorTab::Library => {
            render_room_library_tab(&props, &status_by_id, &actions, cx)
        }
        BotSpaceRoomInspectorTab::Members => {
            render_room_members_tab(&props, &status_by_id, &actions, cx)
        }
    };

    v_flex()
        .w(px(320.0))
        .h_full()
        .flex_none()
        .bg(bg)
        .border_l_1()
        .border_color(border.opacity(0.7))
        .pt(px(props.title_bar_height))
        .child(top_bar)
        .child(hero)
        .child(tabs)
        .child(
            div()
                .id("bot-space-room-inspector-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_3()
                .pb_4()
                .child(body),
        )
        .into_any_element()
}

fn render_room_tab_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_select: Rc<dyn Fn(BotSpaceRoomInspectorTab, &mut Window, &mut App)>,
    tab: BotSpaceRoomInspectorTab,
    cx: &App,
) -> AnyElement {
    let active_bg = cx.theme().background;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;

    h_flex()
        .id(id)
        .flex_1()
        .justify_center()
        .items_center()
        .py(px(5.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .text_xs()
        .when(active, |s| {
            s.bg(active_bg)
                .text_color(fg)
                .font_medium()
                .border_1()
                .border_color(border.opacity(0.5))
        })
        .when(!active, |s| {
            s.text_color(muted).hover(|h| h.text_color(fg))
        })
        .on_click(move |_, window, cx| on_select(tab, window, cx))
        .child(label)
        .into_any_element()
}

fn render_room_details_tab(
    props: &BotSpaceRoomInspectorProps<'_>,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    actions: &BotSpaceRoomInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let danger = cx.theme().danger;

    let room_id = props.room.id.clone();
    let on_save = actions.on_save_title.clone();
    let save_rid = room_id.clone();

    let title_section = v_flex()
        .gap_1p5()
        .child(section_label(text("Group Name", "群组名称", "群組名稱"), cx))
        .child(
            h_flex()
                .gap_1p5()
                .child(div().flex_1().child(Input::new(props.title_input).small()))
                .child(
                    Button::new("bot-room-save-title")
                        .outline()
                        .xsmall()
                        .label(text("Save", "保存", "儲存"))
                        .on_click(move |_, window, cx| on_save(save_rid.clone(), window, cx)),
                ),
        );

    let on_pin = actions.on_toggle_pin.clone();
    let pin_rid = room_id.clone();
    let pin_row = h_flex()
        .items_center()
        .justify_between()
        .px_2p5()
        .py_2()
        .rounded(px(10.0))
        .bg(secondary.opacity(0.55))
        .border_1()
        .border_color(border.opacity(0.5))
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(fg)
                .child(text("Pin to top", "置顶到常用区", "釘選到常用區")),
        )
        .child(
            Switch::new("bot-room-pin-switch")
                .small()
                .checked(props.is_pinned)
                .on_click(move |_, window, cx| on_pin(pin_rid.clone(), window, cx)),
        );

    let mut lead_pills = h_flex().flex_wrap().gap_1p5();
    for member_id in &props.room.member_bot_ids {
        let Some(status) = status_by_id.get(member_id) else {
            continue;
        };
        let is_lead = &props.room.lead_bot_id == member_id;
        let accent = bot_accent_color(status.bot.avatar.tile_color);
        let on_lead = actions.on_set_lead_bot.clone();
        let rid = room_id.clone();
        let bid = member_id.clone();
        lead_pills = lead_pills.child(
            h_flex()
                .id(SharedString::from(format!(
                    "bot-room-lead-{}",
                    member_id.as_str()
                )))
                .items_center()
                .gap_1()
                .pl_1()
                .pr_2()
                .py(px(3.0))
                .rounded_full()
                .cursor_pointer()
                .text_xs()
                .when(is_lead, |s| {
                    s.bg(accent.opacity(0.16))
                        .text_color(fg)
                        .font_medium()
                        .border_1()
                        .border_color(accent.opacity(0.45))
                })
                .when(!is_lead, |s| {
                    s.bg(secondary.opacity(0.55))
                        .text_color(muted)
                        .border_1()
                        .border_color(border.opacity(0.5))
                })
                .on_click(move |_, window, cx| on_lead(rid.clone(), bid.clone(), window, cx))
                .child(render_bot_avatar_circle(
                    &status.bot.avatar,
                    status.expression,
                    18.0,
                    cx,
                ))
                .child(status.bot.name.clone()),
        );
    }

    let sticky_name = props
        .room
        .last_addressed_bot_id
        .as_ref()
        .and_then(|id| status_by_id.get(id).map(|s| s.bot.name.clone()))
        .or_else(|| {
            status_by_id
                .get(&props.room.lead_bot_id)
                .map(|s| s.bot.name.clone())
        })
        .unwrap_or_else(|| text("Lead Bot", "主控 Bot", "主控 Bot").to_string());

    let routing_section = v_flex()
        .gap_2()
        .child(section_label(text("Routing", "消息路由", "訊息路由"), cx))
        .child(
            v_flex()
                .gap_2()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .border_1()
                .border_color(border.opacity(0.5))
                .child(field_caption(text("Lead Bot", "主控 Bot", "主控 Bot"), cx))
                .child(lead_pills)
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .pt_1()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(muted)
                                .child(text("Default next reply", "默认回复对象", "預設回覆對象")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(fg)
                                .child(sticky_name),
                        ),
                ),
        );

    let danger_section = if props.delete_confirm_active {
        let on_cancel = actions.on_cancel_delete.clone();
        let on_confirm = actions.on_confirm_delete.clone();
        let del_rid = room_id.clone();
        v_flex()
            .gap_1p5()
            .p_2p5()
            .rounded(px(10.0))
            .bg(danger.opacity(0.08))
            .border_1()
            .border_color(danger.opacity(0.35))
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(danger)
                    .child(text_filled(
                        "Delete \"{title}\"?",
                        "确定删除“{title}”？",
                        "確定刪除「{title}」？",
                        &[("title", props.room.title.clone())],
                    )),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_1p5()
                    .child(
                        Button::new("bot-room-del-cancel")
                            .ghost()
                            .xsmall()
                            .label(text("Cancel", "取消", "取消"))
                            .on_click(move |_, window, cx| on_cancel(window, cx)),
                    )
                    .child(
                        Button::new("bot-room-del-confirm")
                            .danger()
                            .xsmall()
                            .label(text("Delete", "删除", "刪除"))
                            .on_click(move |_, window, cx| {
                                on_confirm(del_rid.clone(), window, cx)
                            }),
                    ),
            )
    } else {
        let on_req = actions.on_request_delete.clone();
        let del_rid = room_id.clone();
        h_flex().justify_end().child(
            Button::new("bot-room-request-delete")
                .ghost()
                .xsmall()
                .label(text("Delete Group", "删除群组", "刪除群組"))
                .on_click(move |_, window, cx| on_req(del_rid.clone(), window, cx)),
        )
    };

    v_flex()
        .gap_4()
        .child(title_section)
        .child(pin_row)
        .child(routing_section)
        .child(danger_section)
        .into_any_element()
}

fn render_room_library_tab(
    props: &BotSpaceRoomInspectorProps<'_>,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    actions: &BotSpaceRoomInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;

    let mut list = v_flex()
        .gap_2()
        .child(section_label(
            text("Member Libraries", "成员资料库", "成員資料庫"),
            cx,
        ));
    for member_id in &props.room.member_bot_ids {
        let Some(status) = status_by_id.get(member_id) else {
            continue;
        };
        let on_open = actions.on_open_bot_library.clone();
        let bid = member_id.clone();
        list = list.child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .p_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .border_1()
                .border_color(border.opacity(0.5))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(render_bot_avatar_circle(
                            &status.bot.avatar,
                            status.expression,
                            30.0,
                            cx,
                        ))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(fg)
                                        .truncate()
                                        .child(status.bot.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(muted)
                                        .truncate()
                                        .child("MEMORY.md · SOUL.md"),
                                ),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "bot-room-open-lib-{}",
                        member_id.as_str()
                    )))
                    .ghost()
                    .xsmall()
                    .label(text("Open", "查看", "檢視"))
                    .on_click(move |_, window, cx| on_open(bid.clone(), window, cx)),
                ),
        );
    }

    list.into_any_element()
}

fn render_room_members_tab(
    props: &BotSpaceRoomInspectorProps<'_>,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    actions: &BotSpaceRoomInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let primary = cx.theme().primary;

    let room_id = props.room.id.clone();
    let can_remove = props.room.member_bot_ids.len() > 1;

    let mut members_section = v_flex()
        .gap_1p5()
        .child(section_label(text("Members", "当前成员", "目前成員"), cx));

    for member_id in &props.room.member_bot_ids {
        let Some(status) = status_by_id.get(member_id) else {
            continue;
        };
        let is_lead = &props.room.lead_bot_id == member_id;
        let on_remove = actions.on_remove_member.clone();
        let rid = room_id.clone();
        let bid = member_id.clone();

        members_section = members_section.child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_1p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .border_1()
                .border_color(border.opacity(0.5))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(render_bot_avatar_circle(
                            &status.bot.avatar,
                            status.expression,
                            32.0,
                            cx,
                        ))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .text_color(fg)
                                                .truncate()
                                                .child(status.bot.name.clone()),
                                        )
                                        .when(is_lead, |this| {
                                            this.child(
                                                div()
                                                    .px_1p5()
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(primary.opacity(0.14))
                                                    .text_size(px(10.0))
                                                    .font_medium()
                                                    .text_color(primary)
                                                    .child(text("Lead", "主控", "主控")),
                                            )
                                        }),
                                )
                                .when(!status.bot.description.trim().is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(muted)
                                            .truncate()
                                            .child(status.bot.description.clone()),
                                    )
                                }),
                        ),
                )
                .when(can_remove, |this| {
                    this.child(
                        Button::new(SharedString::from(format!(
                            "bot-room-rm-{}",
                            member_id.as_str()
                        )))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Minus)
                        .tooltip(text("Remove member", "移出群组", "移出群組"))
                        .on_click(move |_, window, cx| {
                            on_remove(rid.clone(), bid.clone(), window, cx)
                        }),
                    )
                }),
        );
    }

    let available: Vec<&BotStatusSnapshot> = props
        .all_statuses
        .iter()
        .filter(|s| !props.room.member_bot_ids.contains(&s.bot.id))
        .collect();

    let mut root = v_flex().gap_4().child(members_section);
    if !available.is_empty() {
        let mut add_section = v_flex()
            .gap_1p5()
            .child(section_label(text("Add Member", "添加成员", "新增成員"), cx));
        for status in available {
            let on_add = actions.on_add_member.clone();
            let rid = room_id.clone();
            let bid = status.bot.id.clone();
            add_section = add_section.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(10.0))
                    .hover(|s| s.bg(secondary.opacity(0.6)))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(render_bot_avatar_circle(
                                &status.bot.avatar,
                                status.expression,
                                28.0,
                                cx,
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(fg)
                                    .truncate()
                                    .child(status.bot.name.clone()),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "bot-room-add-{}",
                            status.bot.id.as_str()
                        )))
                        .outline()
                        .xsmall()
                        .icon(IconName::Plus)
                        .label(text("Add", "添加", "新增"))
                        .on_click(move |_, window, cx| {
                            on_add(rid.clone(), bid.clone(), window, cx)
                        }),
                    ),
            );
        }
        root = root.child(add_section);
    }

    root.into_any_element()
}

fn section_label(label: &'static str, cx: &App) -> AnyElement {
    div()
        .text_size(px(11.0))
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(label)
        .into_any_element()
}

fn field_caption(label: &'static str, cx: &App) -> AnyElement {
    div()
        .text_size(px(11.0))
        .text_color(cx.theme().muted_foreground)
        .child(label)
        .into_any_element()
}

fn render_compact_choice_pill(
    id: SharedString,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let primary = cx.theme().primary;
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let bg = cx.theme().background;

    div()
        .id(id)
        .px_2()
        .py(px(3.0))
        .rounded_full()
        .cursor_pointer()
        .text_size(px(11.0))
        .when(selected, |s| {
            s.bg(primary.opacity(0.14))
                .text_color(primary)
                .font_medium()
                .border_1()
                .border_color(primary.opacity(0.35))
        })
        .when(!selected, |s| {
            s.bg(bg)
                .text_color(muted)
                .border_1()
                .border_color(border.opacity(0.6))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label.into())
        .into_any_element()
}

fn format_schedule_short(schedule: &ScheduledTaskSchedule) -> String {
    match schedule {
        ScheduledTaskSchedule::Interval(s) => {
            if s.every_seconds % 3600 == 0 {
                let hrs = (s.every_seconds / 3600).max(1);
                if hrs == 1 {
                    text("Every hour", "每小时", "每小時").to_string()
                } else {
                    text_filled(
                        "Every {n}h",
                        "每 {n} 小时",
                        "每 {n} 小時",
                        &[("n", hrs.to_string())],
                    )
                }
            } else {
                let mins = (s.every_seconds / 60).max(1);
                text_filled(
                    "Every {n}m",
                    "每 {n} 分钟",
                    "每 {n} 分鐘",
                    &[("n", mins.to_string())],
                )
            }
        }
        ScheduledTaskSchedule::Daily(s) => {
            let h = s.local_time_minutes / 60;
            let m = s.local_time_minutes % 60;
            format!(
                "{} {:02}:{:02}",
                text("Daily", "每天", "每天"),
                h,
                m
            )
        }
        ScheduledTaskSchedule::OneShot(_) => text("One-shot", "单次运行", "單次執行").to_string(),
    }
}

fn format_bytes_compact(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Converts a Bot's [`BotExecutionPolicy`] into the simplified delegate toggle.
pub fn is_delegate_policy(policy: &BotExecutionPolicy) -> bool {
    matches!(policy, BotExecutionPolicy::DelegateCodeWork)
}
