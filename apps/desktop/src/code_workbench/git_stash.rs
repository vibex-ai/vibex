use gpui::{
    Anchor, AnyElement, App, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
    prelude::*, px, uniform_list,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Sizable as _,
    StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    v_flex,
};
use vibex_core::{GitStashEntry, GitWorktreeOperationStatus};
use vibex_desktop_model::GitMutationKind;

use super::{
    CODE_WORKBENCH_MAX_EAGER_ROWS, CodeRightRail, CodeWorkbench, GIT_HISTORY_DRAWER_MIN_HEIGHT,
    GIT_STASH_FILES_HOVER_TRACK, GitTreeInteraction, bounded_uniform_range,
    git_history_relative_time, rail_empty, rail_empty_card, rail_surface, skeleton_git_history,
};
use crate::locale;
use crate::motion::{hover_blend, hover_listener};
use crate::typography::code_font_weight;

const GIT_STASH_ROW_HEIGHT: f32 = 60.0;

pub(super) fn stash_display_summary(entry: &GitStashEntry) -> String {
    let raw = entry.summary.trim();
    if let Some(rest) = raw
        .strip_prefix("On ")
        .or_else(|| raw.strip_prefix("WIP on "))
        && let Some((_, message)) = rest.split_once(':')
    {
        let trimmed = message.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if raw.is_empty() {
        entry.reference.clone()
    } else {
        raw.to_string()
    }
}

pub(super) fn stash_short_oid(entry: &GitStashEntry) -> String {
    entry
        .oid
        .as_deref()
        .map(|oid| oid.chars().take(7).collect())
        .filter(|short: &String| !short.is_empty())
        .unwrap_or_else(|| entry.reference.clone())
}

pub(super) fn stash_matches_query(entry: &GitStashEntry, query: &str) -> bool {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    entry.summary.to_ascii_lowercase().contains(&needle)
        || entry.reference.to_ascii_lowercase().contains(&needle)
        || entry
            .branch
            .as_deref()
            .is_some_and(|branch| branch.to_ascii_lowercase().contains(&needle))
        || entry
            .oid
            .as_deref()
            .is_some_and(|oid| oid.to_ascii_lowercase().contains(&needle))
}

pub(super) fn suggested_branch_name(entry: &GitStashEntry) -> String {
    let index = entry
        .reference
        .strip_prefix("stash@{")
        .and_then(|rest| rest.strip_suffix('}'))
        .filter(|digits| !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or("0");
    let slug = entry
        .branch
        .as_deref()
        .map(|branch| {
            branch
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                        ch
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
        })
        .map(|slug| slug.trim_matches('-').to_string())
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| "entry".to_string());
    format!("stash/{slug}-{index}")
}

pub(super) fn localized_stash_conflict_notice(conflict_count: usize, summary: &str) -> String {
    if conflict_count > 0 {
        return match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => {
                format!("储藏应用发生 {conflict_count} 个冲突，原储藏条目已保留。")
            }
            locale::ResolvedLocale::ZhTw => {
                format!("儲藏套用發生 {conflict_count} 個衝突，原儲藏項目已保留。")
            }
            _ => format!(
                "Stash apply had {conflict_count} conflict(s). The stash entry was kept in Stashes."
            ),
        };
    }
    let detail = summary.trim();
    if !detail.is_empty() {
        return locale::localize_error_message(detail);
    }
    locale::text(
        "Stash apply had conflicts. The stash entry was kept in Stashes.",
        "储藏应用发生冲突，原储藏条目已保留。",
        "儲藏套用發生衝突，原儲藏項目已保留。",
    )
    .to_string()
}

pub(super) fn localized_view_stashes_label(count: usize) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("查看 {count} 条储藏"),
        locale::ResolvedLocale::ZhTw => format!("查看 {count} 筆儲藏"),
        _ => {
            if count == 1 {
                "View 1 stash".to_string()
            } else {
                format!("View {count} stashes")
            }
        }
    }
}

pub(super) fn localized_clear_all_stashes_label(count: usize) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("清空全部储藏 ({count})"),
        locale::ResolvedLocale::ZhTw => format!("清空全部儲藏 ({count})"),
        _ => format!("Clear all stashes ({count})"),
    }
}

type StashPushHandler =
    std::rc::Rc<dyn Fn(Option<String>, bool, bool, &mut Window, &mut App) + 'static>;
type StashBranchHandler =
    std::rc::Rc<dyn Fn(GitStashEntry, String, &mut Window, &mut App) + 'static>;

struct StashPushDialogBody {
    on_submit: StashPushHandler,
    message_input: Entity<InputState>,
    selected_count: usize,
    total_count: usize,
    has_untracked_selected: bool,
    has_untracked_any: bool,
    scope_selected_only: bool,
    include_untracked: bool,
    untracked_touched: bool,
}

impl StashPushDialogBody {
    fn new(
        on_submit: StashPushHandler,
        selected_count: usize,
        total_count: usize,
        has_untracked_selected: bool,
        has_untracked_any: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Optional message (e.g. WIP: auth refactor)",
                "可选说明（例如：WIP: 切换分支前储藏登录重构）",
                "可選說明（例如：WIP: 切換分支前儲藏登入重構）",
            ))
        });
        let scope_selected_only = selected_count > 0 && selected_count < total_count;
        let include_untracked = if scope_selected_only {
            has_untracked_selected
        } else {
            has_untracked_any
        };
        let focus_input = message_input.clone();
        window.defer(cx, move |window, cx| {
            focus_input.update(cx, |input, cx| input.focus(window, cx));
        });
        Self {
            on_submit,
            message_input,
            selected_count,
            total_count,
            has_untracked_selected,
            has_untracked_any,
            scope_selected_only,
            include_untracked,
            untracked_touched: false,
        }
    }

    fn submit(&self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.message_input.read(cx).value().to_string();
        let message = (!raw.trim().is_empty()).then(|| raw.trim().to_string());
        let selected_only = self.scope_selected_only;
        let include_untracked = self.include_untracked;
        (self.on_submit)(message, selected_only, include_untracked, window, cx);
    }
}

impl Render for StashPushDialogBody {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_scope_choice = self.selected_count > 0 && self.selected_count < self.total_count;
        let selected_label = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("仅所选更改（{} 个文件）", self.selected_count),
            locale::ResolvedLocale::ZhTw => format!("僅所選變更（{} 個檔案）", self.selected_count),
            _ => format!("Selected changes ({} files)", self.selected_count),
        };
        let all_label = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => {
                format!("全部工作区更改（{} 个文件）", self.total_count)
            }
            locale::ResolvedLocale::ZhTw => {
                format!("全部工作區變更（{} 個檔案）", self.total_count)
            }
            _ => format!("All workspace changes ({} files)", self.total_count),
        };

        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(locale::text(
                                "Message (optional)",
                                "储藏说明（可选）",
                                "儲藏說明（可選）",
                            )),
                    )
                    .child(Input::new(&self.message_input).small().w_full()),
            )
            .when(show_scope_choice, |this| {
                let selected_active = self.scope_selected_only;
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(locale::text("Scope", "储藏范围", "儲藏範圍")),
                        )
                        .child(
                            Button::new("stash-scope-selected")
                                .ghost()
                                .w_full()
                                .justify_start()
                                .px_2p5()
                                .py_1p5()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(if selected_active {
                                    cx.theme().primary.opacity(0.55)
                                } else {
                                    cx.theme().border
                                })
                                .bg(if selected_active {
                                    cx.theme().primary.opacity(0.08)
                                } else {
                                    cx.theme().transparent
                                })
                                .label(selected_label.clone())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.scope_selected_only = true;
                                    if !this.untracked_touched {
                                        this.include_untracked = this.has_untracked_selected;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("stash-scope-all")
                                .ghost()
                                .w_full()
                                .justify_start()
                                .px_2p5()
                                .py_1p5()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(if !selected_active {
                                    cx.theme().primary.opacity(0.55)
                                } else {
                                    cx.theme().border
                                })
                                .bg(if !selected_active {
                                    cx.theme().primary.opacity(0.08)
                                } else {
                                    cx.theme().transparent
                                })
                                .label(all_label.clone())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.scope_selected_only = false;
                                    if !this.untracked_touched {
                                        this.include_untracked = this.has_untracked_any;
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(!show_scope_choice, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(all_label),
                )
            })
            .child(
                Checkbox::new("stash-include-untracked")
                    .small()
                    .checked(self.include_untracked)
                    .label(locale::text(
                        "Include untracked files (-u)",
                        "包含未跟踪文件 (-u)",
                        "包含未追蹤檔案 (-u)",
                    ))
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.include_untracked = *checked;
                        this.untracked_touched = true;
                        cx.notify();
                    })),
            )
    }
}

fn open_stash_push_dialog_with_handler(
    selected_count: usize,
    total_count: usize,
    has_untracked_selected: bool,
    has_untracked_any: bool,
    on_submit: StashPushHandler,
    window: &mut Window,
    cx: &mut App,
) -> Entity<StashPushDialogBody> {
    let body = cx.new(|cx| {
        StashPushDialogBody::new(
            on_submit,
            selected_count,
            total_count,
            has_untracked_selected,
            has_untracked_any,
            window,
            cx,
        )
    });
    let dialog_body = body.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let submit_body = dialog_body.clone();
        dialog
            .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
            .title(locale::text("Stash changes", "储藏更改", "儲藏變更"))
            .child(dialog_body.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("cancel-git-stash-push")
                                .secondary()
                                .label(locale::text("Cancel", "取消", "取消")),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("confirm-git-stash-push")
                                .primary()
                                .label(locale::text("Stash", "储藏", "儲藏")),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                submit_body.update(cx, |this, cx| this.submit(window, cx));
                true
            })
    });
    body
}

pub(super) fn open_stash_push_dialog(
    workbench: WeakEntity<CodeWorkbench>,
    selected_count: usize,
    total_count: usize,
    has_untracked_selected: bool,
    has_untracked_any: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let on_submit: StashPushHandler = std::rc::Rc::new(
        move |message, selected_only, include_untracked, window, cx| {
            let _ = workbench.update(cx, |workbench, cx| {
                workbench.push_stash(message, selected_only, include_untracked, window, cx);
            });
        },
    );
    open_stash_push_dialog_with_handler(
        selected_count,
        total_count,
        has_untracked_selected,
        has_untracked_any,
        on_submit,
        window,
        cx,
    );
}

struct StashBranchDialogBody {
    on_submit: StashBranchHandler,
    entry: GitStashEntry,
    branch_input: Entity<InputState>,
    error: Option<SharedString>,
    _subscription: Subscription,
}

impl StashBranchDialogBody {
    fn new(
        on_submit: StashBranchHandler,
        entry: GitStashEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_name = suggested_branch_name(&entry);
        let branch_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(locale::text("New branch name", "新分支名称", "新分支名稱"))
                .default_value(default_name)
        });
        let subscription = cx.subscribe_in(&branch_input, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) && this.error.take().is_some() {
                cx.notify();
            }
        });
        let focus_input = branch_input.clone();
        window.defer(cx, move |window, cx| {
            focus_input.update(cx, |input, cx| input.focus(window, cx));
        });
        Self {
            on_submit,
            entry,
            branch_input,
            error: None,
            _subscription: subscription,
        }
    }

    fn try_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.branch_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.error = Some(
                locale::text(
                    "Enter a branch name.",
                    "请输入分支名称。",
                    "請輸入分支名稱。",
                )
                .into(),
            );
            cx.notify();
            return false;
        }
        let entry = self.entry.clone();
        (self.on_submit)(entry, name, window, cx);
        true
    }
}

impl Render for StashBranchDialogBody {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = stash_display_summary(&self.entry);
        let description = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!(
                "将基于 {}（{}）创建并切换至新分支，同时弹出该储藏。",
                self.entry.reference, summary
            ),
            locale::ResolvedLocale::ZhTw => format!(
                "將基於 {}（{}）建立並切換至新分支，同時彈出該儲藏。",
                self.entry.reference, summary
            ),
            _ => format!(
                "Creates and checks out a new branch from {} ({}) and pops the stash onto it.",
                self.entry.reference, summary
            ),
        };
        v_flex()
            .gap_2p5()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(description),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(locale::text("Branch name", "新分支名称", "新分支名稱")),
                    )
                    .child(Input::new(&self.branch_input).small().w_full()),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(cx.theme().danger).child(error))
            })
    }
}

fn open_stash_branch_dialog_with_handler(
    entry: GitStashEntry,
    on_submit: StashBranchHandler,
    window: &mut Window,
    cx: &mut App,
) -> Entity<StashBranchDialogBody> {
    let body = cx.new(|cx| StashBranchDialogBody::new(on_submit, entry, window, cx));
    let dialog_body = body.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let submit_body = dialog_body.clone();
        dialog
            .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
            .title(locale::text(
                "Create branch from stash",
                "基于储藏创建分支",
                "基於儲藏建立分支",
            ))
            .child(dialog_body.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("cancel-git-stash-branch")
                                .secondary()
                                .label(locale::text("Cancel", "取消", "取消")),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("confirm-git-stash-branch")
                                .primary()
                                .label(locale::text("Create branch", "创建并切换", "建立並切換")),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                submit_body.update(cx, |this, cx| this.try_submit(window, cx))
            })
    });
    body
}

pub(super) fn open_stash_branch_dialog(
    workbench: WeakEntity<CodeWorkbench>,
    entry: GitStashEntry,
    window: &mut Window,
    cx: &mut App,
) {
    let on_submit: StashBranchHandler = std::rc::Rc::new(move |entry, name, window, cx| {
        let _ = workbench.update(cx, |workbench, cx| {
            workbench.create_branch_from_stash(entry, name, window, cx);
        });
    });
    open_stash_branch_dialog_with_handler(entry, on_submit, window, cx);
}

pub(super) fn open_stash_drop_dialog(
    workbench: WeakEntity<CodeWorkbench>,
    entry: GitStashEntry,
    window: &mut Window,
    cx: &mut App,
) {
    let summary = stash_display_summary(&entry);
    let short_oid = stash_short_oid(&entry);
    let title = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("丢弃储藏「{}」？", entry.reference),
        locale::ResolvedLocale::ZhTw => format!("丟棄儲藏「{}」？", entry.reference),
        _ => format!("Drop \"{}\"?", entry.reference),
    };
    let description = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => {
            format!("将永久删除「{summary}」（{short_oid}）。此操作无法撤销。")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("將永久刪除「{summary}」（{short_oid}）。此操作無法復原。")
        }
        _ => format!("This permanently deletes \"{summary}\" ({short_oid}) and cannot be undone."),
    };
    window.open_dialog(cx, move |dialog, _, _| {
        let workbench = workbench.clone();
        let entry = entry.clone();
        dialog
            .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
            .title(title.clone())
            .child(div().text_sm().child(description.clone()))
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("cancel-git-stash-drop")
                                .secondary()
                                .label(locale::text("Cancel", "取消", "取消")),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("confirm-git-stash-drop")
                                .danger()
                                .label(locale::text("Drop", "丢弃", "丟棄")),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                let entry = entry.clone();
                let _ = workbench.update(cx, |workbench, cx| {
                    workbench.drop_stash(entry, window, cx);
                });
                true
            })
    });
}

pub(super) fn open_stash_clear_dialog(
    workbench: WeakEntity<CodeWorkbench>,
    count: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("清空全部 {count} 条储藏？"),
        locale::ResolvedLocale::ZhTw => format!("清空全部 {count} 筆儲藏？"),
        _ => {
            if count == 1 {
                "Clear 1 stash?".to_string()
            } else {
                format!("Clear all {count} stashes?")
            }
        }
    };
    let description = locale::text(
        "This permanently removes every stash entry in this repository and cannot be undone.",
        "这将永久删除当前仓库中的所有储藏记录，且无法撤销。",
        "這將永久刪除目前儲存庫中的所有儲藏記錄，且無法復原。",
    );
    window.open_dialog(cx, move |dialog, _, _| {
        let workbench = workbench.clone();
        dialog
            .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
            .title(title.clone())
            .child(div().text_sm().child(description))
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("cancel-git-stash-clear")
                                .secondary()
                                .label(locale::text("Cancel", "取消", "取消")),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("confirm-git-stash-clear")
                                .danger()
                                .label(locale::text("Clear all", "全部清空", "全部清空")),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                let _ = workbench.update(cx, |workbench, cx| {
                    workbench.clear_stashes(window, cx);
                });
                true
            })
    });
}

#[allow(clippy::too_many_arguments)]
fn populate_stash_menu(
    mut menu: PopupMenu,
    workbench: WeakEntity<CodeWorkbench>,
    entry: GitStashEntry,
    mutate_available: bool,
    mutations_disabled: bool,
) -> PopupMenu {
    if mutate_available {
        let pop_wb = workbench.clone();
        let pop_entry = entry.clone();
        let apply_wb = workbench.clone();
        let apply_entry = entry.clone();
        let branch_wb = workbench.clone();
        let branch_entry = entry.clone();
        menu = menu
            .item(
                PopupMenuItem::new(locale::text(
                    "Pop stash",
                    "弹出到工作区 (Pop)",
                    "彈出到工作區 (Pop)",
                ))
                .disabled(mutations_disabled)
                .on_click(move |_, window, cx| {
                    let entry = pop_entry.clone();
                    let _ = pop_wb.update(cx, |workbench, cx| {
                        workbench.pop_stash(entry, window, cx);
                    });
                }),
            )
            .item(
                PopupMenuItem::new(locale::text(
                    "Apply stash",
                    "应用到工作区 (Apply)",
                    "套用到工作區 (Apply)",
                ))
                .disabled(mutations_disabled)
                .on_click(move |_, window, cx| {
                    let entry = apply_entry.clone();
                    let _ = apply_wb.update(cx, |workbench, cx| {
                        workbench.apply_stash(entry, window, cx);
                    });
                }),
            )
            .item(
                PopupMenuItem::new(locale::text(
                    "Create branch from stash",
                    "基于此储藏创建分支",
                    "基於此儲藏建立分支",
                ))
                .icon(Icon::default().path("icons/vibex/git-branch.svg"))
                .disabled(mutations_disabled)
                .on_click(move |_, window, cx| {
                    open_stash_branch_dialog(branch_wb.clone(), branch_entry.clone(), window, cx);
                }),
            )
            .separator();
    }

    let inspect_wb = workbench.clone();
    let inspect_entry = entry.clone();
    let copy_ref = entry.reference.clone();
    menu = menu
        .item(
            PopupMenuItem::new(locale::text(
                "View full diff",
                "查看完整差异",
                "檢視完整差異",
            ))
            .on_click(move |_, _, cx| {
                let entry = inspect_entry.clone();
                let _ = inspect_wb.update(cx, |workbench, cx| {
                    workbench.request_preview_panel(cx);
                    workbench.open_stash(entry, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new(locale::text("Copy reference", "复制引用", "複製參照")).on_click(
                move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_ref.clone()));
                },
            ),
        );

    if mutate_available {
        let drop_wb = workbench;
        let drop_entry = entry;
        menu = menu.separator().item(
            PopupMenuItem::new(locale::text("Drop stash", "丢弃此储藏", "丟棄此儲藏"))
                .icon(Icon::default().path("icons/vibex/trash-2.svg"))
                .disabled(mutations_disabled)
                .on_click(move |_, window, cx| {
                    open_stash_drop_dialog(drop_wb.clone(), drop_entry.clone(), window, cx);
                }),
        );
    }

    menu
}

impl CodeRightRail {
    pub(super) fn git_stash_mutations_fenced(&self) -> bool {
        let lifecycle_fenced = self.projection.lifecycle_view.as_ref().is_some_and(|view| {
            view.target_owned
                && view.operation.as_ref().is_some_and(|operation| {
                    matches!(
                        operation.status,
                        GitWorktreeOperationStatus::NeedsResolution
                            | GitWorktreeOperationStatus::NeedsAttention
                    )
                })
        });
        let active_op_fenced = self
            .projection
            .git
            .active_operation
            .as_deref()
            .is_some_and(|op| matches!(op, "rebase" | "merge"));
        lifecycle_fenced || active_op_fenced || self.projection.lifecycle_action_pending
    }

    pub(super) fn render_git_stashes(
        &mut self,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let git = &self.projection.git;
        let stashes = git.stashes.clone();
        let stashes_loaded = git.stashes_loaded;
        let stashes_loading = git.stashes_loading;
        let mutate_available = git.stash_mutate_available;
        let change_count = git.change_count;
        let selected_count = git.selected_count;
        let has_untracked_selected = git.has_untracked_selected;
        let has_untracked_any = git.has_untracked_any;
        let current_branch = git.current_branch.clone();
        let selected_stash_id = git.selected_stash_id.clone();
        let scroll_handle = git.stash_scroll.clone();
        let fenced = self.git_stash_mutations_fenced();
        let mutations_disabled = pending || fenced;
        let search_query = self.stash_search_input.read(cx).value().to_string();

        let filtered = stashes
            .iter()
            .filter(|entry| stash_matches_query(entry, &search_query))
            .cloned()
            .collect::<Vec<_>>();
        let filtered_count = filtered.len();
        let filtered_rows = std::sync::Arc::new(filtered);
        let body_size_target = cx.weak_entity();

        let stash_list = if stashes.is_empty() {
            if !stashes_loaded && stashes_loading {
                skeleton_git_history(cx)
            } else {
                let wb_push = self.workbench.downgrade();
                v_flex()
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .gap_2p5()
                    .px_4()
                    .py_6()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_center()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(locale::text("No stashes", "暂无储藏", "尚無儲藏")),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_center()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(if change_count > 0 {
                                locale::text(
                                    "Save uncommitted changes here to switch tasks cleanly.",
                                    "可将未提交的更改临时储藏于此，便于切换分支或处理其他任务。",
                                    "可將未提交的變更暫時儲藏於此，便於切換分支或處理其他任務。",
                                )
                            } else {
                                locale::text(
                                    "When you have uncommitted changes, stash them from the Changes toolbar or here.",
                                    "当工作区存在未提交更改时，可在此或「更改」工具栏中创建储藏。",
                                    "當工作區存在未提交變更時，可在此或「變更」工具列中建立儲藏。",
                                )
                            }),
                    )
                    .when(mutate_available && change_count > 0, |this| {
                        this.child(
                            Button::new("empty-stash-current-changes")
                                .small()
                                .secondary()
                                .icon(Icon::default().path("icons/vibex/archive.svg"))
                                .label(locale::text(
                                    "Stash current changes",
                                    "储藏当前更改",
                                    "儲藏目前變更",
                                ))
                                .disabled(mutations_disabled)
                                .on_click(move |_, window, cx| {
                                    open_stash_push_dialog(
                                        wb_push.clone(),
                                        selected_count,
                                        change_count,
                                        has_untracked_selected,
                                        has_untracked_any,
                                        window,
                                        cx,
                                    );
                                }),
                        )
                    })
                    .into_any_element()
            }
        } else if filtered_count == 0 {
            rail_empty_card(
                locale::text(
                    "No matching stashes",
                    "未找到匹配的储藏",
                    "找不到相符的儲藏",
                ),
                locale::text(
                    "Try a different message, branch, or stash reference.",
                    "请尝试搜索其他说明、分支名或储藏引用。",
                    "請嘗試搜尋其他說明、分支名稱或儲藏參照。",
                ),
                cx,
            )
        } else {
            let selected_for_rows = selected_stash_id.clone();
            let current_branch_for_rows = current_branch.clone();
            div()
                .id("code-workbench-git-stashes-viewport")
                .relative()
                .size_full()
                .min_h_0()
                .overflow_hidden()
                .px_2()
                .py_1p5()
                .child(
                    uniform_list(
                        "git-stash-rows",
                        filtered_count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            let range = bounded_uniform_range(
                                range,
                                filtered_count,
                                CODE_WORKBENCH_MAX_EAGER_ROWS,
                            );
                            range
                                .filter_map(|index| {
                                    let entry = filtered_rows.get(index)?.clone();
                                    let prev_entry = index
                                        .checked_sub(1)
                                        .and_then(|i| filtered_rows.get(i))
                                        .cloned();
                                    let next_entry = filtered_rows.get(index + 1).cloned();
                                    Some((entry, prev_entry, next_entry))
                                })
                                .map(|(entry, prev_entry, next_entry)| {
                                    this.render_git_stash_row(
                                        entry,
                                        prev_entry,
                                        next_entry,
                                        selected_for_rows.as_deref(),
                                        current_branch_for_rows.as_deref(),
                                        mutate_available,
                                        mutations_disabled,
                                        cx,
                                    )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&scroll_handle)
                    .size_full(),
                )
                .into_any_element()
        };

        let selected_entry = selected_stash_id.as_deref().and_then(|id| {
            stashes
                .iter()
                .find(|entry| entry.stable_id() == id)
                .cloned()
        });

        let body = if let Some(entry) = selected_entry {
            let drawer_height = self.history_drawer_height;
            v_flex()
                .relative()
                .size_full()
                .min_h_0()
                .child(v_flex().flex_1().min_h_0().child(stash_list))
                .child(
                    v_flex()
                        .h(px(drawer_height))
                        .min_h(px(GIT_HISTORY_DRAWER_MIN_HEIGHT))
                        .flex_none()
                        .child(self.render_git_history_drawer_resize_handle(cx))
                        .child(div().flex_1().min_h_0().child(self.render_git_stash_drawer(
                            entry,
                            current_branch.as_deref(),
                            mutate_available,
                            mutations_disabled,
                            cx,
                        ))),
                )
        } else {
            v_flex().size_full().min_h_0().child(stash_list)
        };

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .on_prepaint(move |bounds, _, cx| {
                let height = f32::from(bounds.size.height);
                if !height.is_finite() || height <= 0.0 {
                    return;
                }
                let Some(target) = body_size_target.upgrade() else {
                    return;
                };
                if (target.read(cx).history_body_height - height).abs() < f32::EPSILON {
                    return;
                }
                target.update(cx, |this, cx| this.record_history_body_height(height, cx));
            })
            .child(body)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_git_stash_row(
        &mut self,
        entry: GitStashEntry,
        prev_entry: Option<GitStashEntry>,
        next_entry: Option<GitStashEntry>,
        selected_id: Option<&str>,
        current_branch: Option<&str>,
        mutate_available: bool,
        mutations_disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stable_id = entry.stable_id().to_string();
        let selected = selected_id == Some(stable_id.as_str());
        let summary = stash_display_summary(&entry);
        let other_branch = entry
            .branch
            .as_deref()
            .is_some_and(|branch| current_branch.is_some_and(|current| current != branch));
        let accessible_name = format!("{summary}; {}", entry.reference);
        let click_wb = self.workbench.downgrade();
        let click_entry = entry.clone();
        let key_wb = self.workbench.downgrade();
        let key_entry = entry.clone();
        let menu_wb = self.workbench.downgrade();
        let menu_entry = entry.clone();
        let ctx_wb = self.workbench.downgrade();
        let ctx_entry = entry.clone();
        let is_dark = cx.theme().is_dark();
        let hover_key = crate::motion::hover_key("git-stash-card", &stable_id);

        div()
            .h(px(GIT_STASH_ROW_HEIGHT))
            .w_full()
            .flex_none()
            .min_w_0()
            .pb_1()
            .child(
                v_flex()
                    .id(format!("git-stash-card:{stable_id}"))
                    .h_full()
                    .min_w_0()
                    .w_full()
                    .justify_center()
                    .gap_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if selected {
                        cx.theme().primary.opacity(0.52)
                    } else {
                        cx.theme().border.opacity(0.55)
                    })
                    .px_2()
                    .focusable()
                    .tab_index(0)
                    .aria_label(accessible_name)
                    .on_hover(hover_listener(cx.entity_id(), hover_key.clone()))
                    .bg(hover_blend(
                        &hover_key,
                        if selected {
                            cx.theme().primary.opacity(0.10)
                        } else {
                            cx.theme().background.opacity(0.50)
                        },
                        crate::theme::hover_wash(is_dark),
                    ))
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .font_semibold()
                                    .child(summary),
                            )
                            .child(
                                div()
                                    .id(format!("git-stash-row-more-wrap:{stable_id}"))
                                    .flex_none()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        Button::new(format!("git-stash-row-more:{stable_id}"))
                                            .xsmall()
                                            .ghost()
                                            .compact()
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .p_0()
                                            .icon(IconName::Ellipsis)
                                            .tooltip(locale::text(
                                                "Stash actions",
                                                "储藏操作",
                                                "儲藏操作",
                                            ))
                                            .dropdown_menu(move |menu, _, _| {
                                                populate_stash_menu(
                                                    menu,
                                                    menu_wb.clone(),
                                                    menu_entry.clone(),
                                                    mutate_available,
                                                    mutations_disabled,
                                                )
                                            })
                                            .anchor(Anchor::TopRight),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .when_some(entry.branch.clone(), |this, branch| {
                                this.child(
                                    div()
                                        .max_w(px(108.0))
                                        .flex_none()
                                        .truncate()
                                        .rounded(px(3.0))
                                        .border_1()
                                        .border_color(if other_branch {
                                            cx.theme().warning.opacity(0.45)
                                        } else {
                                            cx.theme().border.opacity(0.65)
                                        })
                                        .bg(if other_branch {
                                            cx.theme().warning.opacity(0.12)
                                        } else {
                                            cx.theme().accent.opacity(0.45)
                                        })
                                        .px_1()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(if other_branch {
                                            cx.theme().warning
                                        } else {
                                            cx.theme().accent_foreground
                                        })
                                        .child(branch),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(git_history_relative_time(entry.created_at_ms)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_weight(code_font_weight(cx))
                                    .font_features(crate::typography::tabular_numerals())
                                    .child(entry.reference.clone()),
                            ),
                    )
                    .on_click(move |_, _, cx| {
                        let entry = click_entry.clone();
                        let _ = click_wb.update(cx, |workbench, cx| {
                            workbench.request_preview_panel(cx);
                            workbench.open_stash(entry, cx);
                        });
                    })
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "enter" | "space" => {
                                let entry = key_entry.clone();
                                let _ = key_wb.update(cx, |workbench, cx| {
                                    workbench.request_preview_panel(cx);
                                    workbench.open_stash(entry, cx);
                                });
                                cx.stop_propagation();
                            }
                            "up" => {
                                if let Some(prev) = prev_entry.clone() {
                                    let _ = key_wb.update(cx, |workbench, cx| {
                                        workbench.open_stash(prev, cx);
                                    });
                                    cx.stop_propagation();
                                }
                            }
                            "down" => {
                                if let Some(next) = next_entry.clone() {
                                    let _ = key_wb.update(cx, |workbench, cx| {
                                        workbench.open_stash(next, cx);
                                    });
                                    cx.stop_propagation();
                                }
                            }
                            "escape" if selected => {
                                let _ = key_wb.update(cx, |workbench, cx| {
                                    workbench.git.clear_stash_selection();
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }
                            "delete" | "backspace" if mutate_available && !mutations_disabled => {
                                open_stash_drop_dialog(
                                    key_wb.clone(),
                                    key_entry.clone(),
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    })
                    .context_menu(move |menu, _, _| {
                        populate_stash_menu(
                            menu,
                            ctx_wb.clone(),
                            ctx_entry.clone(),
                            mutate_available,
                            mutations_disabled,
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_git_stash_drawer(
        &mut self,
        entry: GitStashEntry,
        current_branch: Option<&str>,
        mutate_available: bool,
        mutations_disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let git = &self.projection.git;
        let stable_id = entry.stable_id().to_string();
        let detail_loaded =
            git.stash_detail_loaded && git.selected_stash_id.as_deref() == Some(stable_id.as_str());
        let total_rows = git.stash_rows.len();
        let rows = git
            .stash_rows
            .iter()
            .take(200)
            .map(|item| (item.row.clone(), item.change.clone()))
            .collect::<Vec<_>>();
        let summary = stash_display_summary(&entry);
        let file_count = if detail_loaded {
            git.stash_file_count
        } else {
            0
        };
        let additions = if detail_loaded {
            git.stash_additions
        } else {
            0
        };
        let deletions = if detail_loaded {
            git.stash_deletions
        } else {
            0
        };
        let pending_kind = git.pending_kind;
        let other_branch = entry
            .branch
            .as_deref()
            .filter(|branch| current_branch.is_some_and(|current| current != *branch));
        let context = GitTreeInteraction::Stash {
            oid: stable_id,
            stash_ref: entry.reference.clone(),
            summary: summary.clone(),
        };
        let pop_entry = entry.clone();
        let apply_entry = entry.clone();
        let more_wb = self.workbench.downgrade();
        let more_entry = entry.clone();

        v_flex()
            .size_full()
            .min_h_0()
            .bg(rail_surface(cx))
            .child(
                v_flex()
                    .flex_none()
                    .min_w_0()
                    .gap_1p5()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.72))
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div().min_w_0().truncate().text_sm().font_semibold().child(
                                            locale::text("Changed files", "变更文件", "變更檔案"),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(cx.theme().border.opacity(0.70))
                                            .px_1p5()
                                            .py_0p5()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .font_weight(code_font_weight(cx))
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(entry.reference.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .gap_1p5()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_weight(code_font_weight(cx))
                                    .font_features(crate::typography::tabular_numerals())
                                    .text_xs()
                                    .font_semibold()
                                    .child(
                                        div()
                                            .text_color(cx.theme().sidebar_foreground.opacity(0.45))
                                            .child(file_count.to_string()),
                                    )
                                    .child(
                                        div()
                                            .text_color(if additions > 0 {
                                                cx.theme().success
                                            } else {
                                                cx.theme().sidebar_foreground.opacity(0.35)
                                            })
                                            .child(format!("+{additions}")),
                                    )
                                    .child(
                                        div()
                                            .text_color(if deletions > 0 {
                                                cx.theme().danger
                                            } else {
                                                cx.theme().sidebar_foreground.opacity(0.35)
                                            })
                                            .child(format!("-{deletions}")),
                                    ),
                            )
                            .child(
                                Button::new("close-git-stash-drawer")
                                    .ml_1()
                                    .small()
                                    .ghost()
                                    .compact()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .p_0()
                                    .icon(IconName::Close)
                                    .tooltip(locale::text(
                                        "Close changed files drawer",
                                        "关闭变更文件抽屉",
                                        "關閉變更檔案抽屜",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.update_workbench(cx, |workbench, cx| {
                                            workbench.git.clear_stash_selection();
                                            cx.notify();
                                        })
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    )
                    .when_some(other_branch, |this, branch| {
                        this.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().warning)
                                .child(match locale::current_locale() {
                                    locale::ResolvedLocale::ZhCn => {
                                        format!("创建于其他分支：{branch}")
                                    }
                                    locale::ResolvedLocale::ZhTw => {
                                        format!("建立於其他分支：{branch}")
                                    }
                                    _ => format!("Created on branch {branch}"),
                                }),
                        )
                    })
                    .when(mutate_available, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("git-stash-drawer-pop")
                                        .small()
                                        .secondary()
                                        .label(locale::text("Pop", "弹出", "彈出"))
                                        .loading(pending_kind == Some(GitMutationKind::StashPop))
                                        .disabled(mutations_disabled)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let entry = pop_entry.clone();
                                            this.update_workbench(cx, |workbench, cx| {
                                                workbench.pop_stash(entry, window, cx);
                                            });
                                        })),
                                )
                                .child(
                                    Button::new("git-stash-drawer-apply")
                                        .small()
                                        .outline()
                                        .label(locale::text("Apply", "应用", "套用"))
                                        .loading(pending_kind == Some(GitMutationKind::StashApply))
                                        .disabled(mutations_disabled)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let entry = apply_entry.clone();
                                            this.update_workbench(cx, |workbench, cx| {
                                                workbench.apply_stash(entry, window, cx);
                                            });
                                        })),
                                )
                                .child(
                                    Button::new("git-stash-drawer-more")
                                        .small()
                                        .ghost()
                                        .compact()
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .p_0()
                                        .icon(IconName::Ellipsis)
                                        .tooltip(locale::text(
                                            "More stash actions",
                                            "更多储藏操作",
                                            "更多儲藏操作",
                                        ))
                                        .dropdown_menu(move |menu, _, _| {
                                            populate_stash_menu(
                                                menu,
                                                more_wb.clone(),
                                                more_entry.clone(),
                                                mutate_available,
                                                mutations_disabled,
                                            )
                                        })
                                        .anchor(Anchor::BottomLeft),
                                ),
                        )
                    }),
            )
            .child(if !detail_loaded {
                rail_empty(
                    locale::text(
                        "Loading changed files",
                        "正在加载变更文件",
                        "正在載入變更檔案",
                    ),
                    cx,
                )
            } else if rows.is_empty() {
                rail_empty(
                    locale::text(
                        "No files changed in this stash.",
                        "此储藏没有变更文件。",
                        "此儲藏沒有變更檔案。",
                    ),
                    cx,
                )
            } else {
                div()
                    .id("code-workbench-git-stash-files-viewport")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_hover(crate::motion::hover_track_container_listener(
                        cx.entity_id(),
                        GIT_STASH_FILES_HOVER_TRACK,
                    ))
                    .child(crate::motion::hover_track_backdrop(
                        GIT_STASH_FILES_HOVER_TRACK,
                        crate::theme::hover_wash(cx.theme().is_dark()),
                        cx.has_active_drag(),
                    ))
                    .child(
                        v_flex()
                            .id("git-stash-drawer-rows")
                            .size_full()
                            .overflow_y_scroll()
                            .px_2()
                            .py_1p5()
                            .children(rows.into_iter().map(|(row, change)| {
                                self.render_git_tree_row(row, change, context.clone(), cx)
                            }))
                            .when(total_rows > 200, |this| {
                                this.child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(match locale::current_locale() {
                                            locale::ResolvedLocale::ZhCn => {
                                                format!("共 {total_rows} 项（仅展示前 200 项）")
                                            }
                                            locale::ResolvedLocale::ZhTw => {
                                                format!("共 {total_rows} 項（僅顯示前 200 項）")
                                            }
                                            _ => {
                                                format!("Showing first 200 of {total_rows} entries")
                                            }
                                        }),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Focusable as _;

    fn sample_entry(
        reference: &str,
        oid: Option<&str>,
        summary: &str,
        branch: Option<&str>,
    ) -> GitStashEntry {
        GitStashEntry {
            reference: reference.to_string(),
            oid: oid.map(str::to_string),
            summary: summary.to_string(),
            branch: branch.map(str::to_string),
            created_at_ms: Some(1_700_000_000_000),
        }
    }

    #[test]
    fn stash_display_summary_strips_redundant_branch_prefix() {
        let on_branch = sample_entry(
            "stash@{0}",
            Some("abc123456"),
            "On main: auth cleanup",
            Some("main"),
        );
        assert_eq!(stash_display_summary(&on_branch), "auth cleanup");

        let wip = sample_entry(
            "stash@{1}",
            Some("def789012"),
            "WIP on feat/ui: 1234abc fix bar",
            Some("feat/ui"),
        );
        assert_eq!(stash_display_summary(&wip), "1234abc fix bar");

        let plain = sample_entry("stash@{2}", None, "manual label", None);
        assert_eq!(stash_display_summary(&plain), "manual label");
    }

    #[test]
    fn stash_query_matches_summary_branch_ref_and_oid() {
        let entry = sample_entry(
            "stash@{2}",
            Some("9f8e7d6c5b4a"),
            "On feat/login: save tokens",
            Some("feat/login"),
        );
        assert!(stash_matches_query(&entry, ""));
        assert!(stash_matches_query(&entry, "TOKENS"));
        assert!(stash_matches_query(&entry, "feat/login"));
        assert!(stash_matches_query(&entry, "stash@{2}"));
        assert!(stash_matches_query(&entry, "9f8e7d"));
        assert!(!stash_matches_query(&entry, "unrelated"));
    }

    #[test]
    fn suggested_branch_name_sanitizes_branch_and_keeps_index() {
        let entry = sample_entry("stash@{3}", None, "WIP", Some("feat/my branch"));
        assert_eq!(suggested_branch_name(&entry), "stash/feat-my-branch-3");

        let detached = sample_entry("stash@{0}", None, "WIP", None);
        assert_eq!(suggested_branch_name(&detached), "stash/entry-0");
    }

    struct EmptyDialogHost;

    impl Render for EmptyDialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    type StashPushCalls = std::rc::Rc<std::cell::RefCell<Vec<(Option<String>, bool, bool)>>>;

    #[gpui::test]
    fn stash_push_dialog_enter_submits_once_and_preserves_underlying_dialog(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let calls = StashPushCalls::default();
        let calls_cb = calls.clone();
        let body = cx.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| dialog.title("Underlying"));
            window.draw(cx).clear(cx);
            open_stash_push_dialog_with_handler(
                0,
                3,
                false,
                true,
                std::rc::Rc::new(move |message, selected_only, include_untracked, _, _| {
                    calls_cb
                        .borrow_mut()
                        .push((message, selected_only, include_untracked));
                }),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let focus = body.read(cx).message_input.focus_handle(cx);
            assert!(focus.is_focused(window), "message input should auto-focus");
        });

        cx.simulate_input("WIP: auth");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert_eq!(
            *calls.borrow(),
            vec![(Some("WIP: auth".to_string()), false, true)],
            "Enter must submit stash push exactly once"
        );
        cx.update(|window, cx| {
            assert!(
                window.has_active_dialog(cx),
                "Enter must close only the stash push dialog and preserve the underlying dialog"
            );
            window.close_dialog(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
        });
    }

    #[gpui::test]
    fn stash_branch_dialog_enter_submits_once_and_preserves_underlying_dialog(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let calls: std::rc::Rc<std::cell::RefCell<Vec<(String, String)>>> = std::rc::Rc::default();
        let calls_cb = calls.clone();
        let entry = sample_entry("stash@{3}", None, "WIP", Some("feat/my branch"));
        let body = cx.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| dialog.title("Underlying"));
            window.draw(cx).clear(cx);
            open_stash_branch_dialog_with_handler(
                entry,
                std::rc::Rc::new(move |entry, name, _, _| {
                    calls_cb.borrow_mut().push((entry.reference, name));
                }),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let focus = body.read(cx).branch_input.focus_handle(cx);
            assert!(focus.is_focused(window), "branch input should auto-focus");
        });

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert_eq!(
            *calls.borrow(),
            vec![(
                "stash@{3}".to_string(),
                "stash/feat-my-branch-3".to_string()
            )],
            "Enter must submit stash branch creation exactly once"
        );
        cx.update(|window, cx| {
            assert!(
                window.has_active_dialog(cx),
                "Enter must close only the stash branch dialog and preserve the underlying dialog"
            );
            window.close_dialog(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
        });
    }

    #[gpui::test]
    fn stash_branch_dialog_enter_with_empty_name_keeps_dialog_open_and_sets_error(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let calls: std::rc::Rc<std::cell::RefCell<Vec<(String, String)>>> = std::rc::Rc::default();
        let calls_cb = calls.clone();
        let entry = sample_entry("stash@{0}", None, "WIP", None);
        let body = cx.update(|window, cx| {
            open_stash_branch_dialog_with_handler(
                entry,
                std::rc::Rc::new(move |entry, name, _, _| {
                    calls_cb.borrow_mut().push((entry.reference, name));
                }),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let branch_input = body.read(cx).branch_input.clone();
            branch_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert!(calls.borrow().is_empty());
        cx.update(|window, cx| {
            assert!(
                body.read(cx).error.is_some(),
                "empty branch name must surface validation error"
            );
            assert!(
                window.has_active_dialog(cx),
                "Enter with empty branch name must keep the dialog open"
            );
        });
    }
}
