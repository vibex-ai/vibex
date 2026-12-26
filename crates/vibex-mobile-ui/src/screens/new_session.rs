//! A session being written: the conversation page before its first message.
//!
//! A new session has no page of its own. It takes the transcript's place under
//! the conversation's header: a greeting and a few ways to begin where the
//! messages will be, and the prompt card where it always is, with the two
//! things a first message also has to say on its control row: where the
//! session runs, and what runs it.
//!
//! The options come from the runtime itself (`list_workspaces` and
//! `list_runtime_options`): a workspace names the project it belongs to and
//! its root, and a runtime is one Agent/model/auth selection the runtime is
//! ready to run. The page only carries ids; the app's service owns the
//! records and the create call.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{TouchEvent, TouchPhase, element::ImageSrc, prelude::*};

use crate::screens::{
    bot_chat::{BotAvatarRenderer, render_bot_avatar},
    bot_room::{BotRoomMemberView, BotRoomReplyModeView, render_bot_room_avatar},
    session::{
        self, AttachmentItem, BrowseDirs, CommandEntry, CommandQuery, MentionQuery, PaletteStatus,
        RuntimePanel, RuntimePickerHost, RuntimeSummaryView,
    },
};

type Action = Rc<dyn Fn()>;

/// Which creation flow is active on the mobile creation page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewSessionMode {
    #[default]
    Session,
    Bot,
    Group,
}

/// One curated Bot silhouette preset offered in the mobile New Bot creator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewBotPresetView {
    pub id: String,
    pub name: String,
    pub traits: String,
    pub default_color_id: String,
    pub preview_svg: String,
}

/// One Bot accent palette swatch offered in the mobile New Bot creator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewBotColorChoice {
    pub id: String,
    pub label: String,
    /// 24-bit `0xRRGGBB` color swatch value.
    pub hex: u32,
}

/// Bot conversational reply style choice mirrored from `vibex_core::BotReplyStyle`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewBotReplyStyle {
    Concise,
    #[default]
    WarmDetailed,
    BulletPoints,
    ChattyBurst,
}

/// Bot execution autonomy level mirrored from `vibex_core::BotAutonomyPreset`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewBotAutonomy {
    Cautious,
    #[default]
    StandardEngineering,
    HighAutonomy,
}

/// Renders live SVG avatar markup for `(preset_id, color_id)` in New Bot mode.
pub type NewBotPreviewRenderer = Rc<dyn Fn(&str, &str) -> String>;

/// Host bindings for the mobile-native **New Bot** creation mode.
#[derive(Clone)]
pub struct NewBotHost {
    pub enabled: Signal<bool>,
    pub presets: Vec<NewBotPresetView>,
    pub colors: Vec<NewBotColorChoice>,
    pub selected_preset_id: Signal<String>,
    pub selected_color_id: Signal<String>,
    /// Renders live preview SVG markup for `(preset_id, color_id)`.
    pub render_preview_svg: NewBotPreviewRenderer,
    pub name: Signal<String>,
    pub description: Signal<String>,
    pub reply_style: Signal<NewBotReplyStyle>,
    pub autonomy: Signal<NewBotAutonomy>,
    pub allowed_project_ids: Signal<Vec<String>>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub on_create: Action,
}

/// Host bindings for the mobile-native **New Group Chat (Bot Room)** creation mode.
#[derive(Clone)]
pub struct NewBotRoomHost {
    pub enabled: Signal<bool>,
    pub available_bots: Signal<Vec<BotRoomMemberView>>,
    pub title: Signal<String>,
    pub selected_bot_ids: Signal<Vec<String>>,
    pub lead_bot_id: Signal<Option<String>>,
    pub reply_mode: Signal<BotRoomReplyModeView>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_create: Action,
}

/// One directory inside the authority's browse roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
}
use crate::{
    copy, theme,
    ui::{action, brand, compose, field, sheet as chrome, surface},
};

/// A workspace the new session can live in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceChoice {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub detail: String,
}

/// Where a new session is filed in the sidebar: under a folder or inside a
/// session group. `None` files it at the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewSessionFilingTarget {
    Folder(String),
    Group(String),
}

impl NewSessionFilingTarget {
    pub fn id(&self) -> &str {
        match self {
            Self::Folder(id) | Self::Group(id) => id,
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self, Self::Group(_))
    }
}

/// One folder or session group a project offers on the new-session page, in
/// sidebar tree order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSessionFilingChoice {
    pub target: NewSessionFilingTarget,
    pub label: String,
    pub depth: usize,
    pub project_id: String,
    pub workspace_id: Option<String>,
}

/// What the page may do, and the state it shows.
#[derive(Clone)]
pub struct NewSessionHost {
    /// Active creation mode (`Session`, `Bot`, or `Group`).
    pub mode: Signal<NewSessionMode>,
    /// Optional Bot creation host bindings. When `Some` and `enabled`, the
    /// creation page offers a segmented `[New session | New Bot | New group]` switcher.
    pub bot: Option<NewBotHost>,
    /// Optional Bot Group Room creation host bindings.
    pub bot_room: Option<NewBotRoomHost>,
    pub workspaces: Signal<Vec<WorkspaceChoice>>,
    /// The chosen workspace's id.
    pub workspace: Signal<Option<String>>,
    /// Folders and session groups offered across projects, in sidebar order.
    /// Filtered to the chosen workspace and location on the page itself.
    pub filing_choices: Signal<Vec<NewSessionFilingChoice>>,
    /// Where the new session will be filed (`None` means the project root).
    pub filing_target: Signal<Option<NewSessionFilingTarget>>,
    /// The Session settings picker shared with open sessions.
    pub runtime: RuntimePickerHost,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub on_create: Rc<dyn Fn()>,
    pub on_create_temporary: Rc<dyn Fn()>,
    /// The session's optional title, first message and its attachments.
    pub title: Signal<String>,
    pub prompt: Signal<String>,
    pub attachments: Signal<Vec<AttachmentItem>>,
    pub on_attach_image: Action,
    pub on_attach_file: Action,
    pub on_remove_attachment: Rc<dyn Fn(&str)>,
    /// The `/`, `@`, and `$` palettes shared with open sessions.
    pub commands: Signal<Vec<CommandEntry>>,
    pub commands_status: Signal<PaletteStatus>,
    pub mentions: Signal<Vec<CommandEntry>>,
    pub mentions_status: Signal<PaletteStatus>,
    pub skills: Signal<Vec<CommandEntry>>,
    pub skills_status: Signal<PaletteStatus>,
    pub on_command_query: CommandQuery,
    pub on_mention_query: MentionQuery,
    pub on_skill_query: MentionQuery,
    pub on_arm_entry: Rc<dyn Fn(&str)>,
    /// A branch name and optional base ref for a new worktree.
    pub worktree_branch: Signal<String>,
    pub base_ref: Signal<String>,
    pub on_create_worktree: Rc<dyn Fn()>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Location {
    #[default]
    Workspace,
    Worktree,
    Temporary,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Location,
    Filing,
    Attachment,
}

/// The page under the conversation's header while a session is being
/// written: the blank canvas, the prompt card, and the sheets its choices
/// open.
pub fn new_session(host: NewSessionHost) -> impl IntoElement {
    let picker = signal(None::<Picker>);
    let location = signal(Location::Workspace);
    let runtime_panel = signal(RuntimePanel::Model);
    let error = host.error;
    let busy = host.busy;
    let workspace = host.workspace;
    let workspaces = host.workspaces;
    let filing_choices = host.filing_choices;
    let filing_target = host.filing_target;
    let runtime = host.runtime.clone();
    let runtime_summary = runtime.summary;
    let runtime_busy = runtime.busy;
    let on_open_runtime = runtime.on_open.clone();
    let on_open_runtime_hero = runtime.on_open.clone();
    let commands = host.commands;
    let commands_status = host.commands_status;
    let mentions = host.mentions;
    let mentions_status = host.mentions_status;
    let skills = host.skills;
    let skills_status = host.skills_status;
    let on_command_query = host.on_command_query.clone();
    let on_mention_query = host.on_mention_query.clone();
    let on_skill_query = host.on_skill_query.clone();
    let on_arm_entry = host.on_arm_entry.clone();
    let workspace_name = move || {
        workspaces.with(|choices| {
            workspace
                .with(|selected| {
                    choices
                        .iter()
                        .find(|choice| selected.as_ref() == Some(&choice.id))
                })
                .map(|choice| choice.name.clone())
        })
    };
    let location_icon = move || match location.get() {
        Location::Workspace => icon!("folder"),
        Location::Worktree => icon!("git-branch"),
        Location::Temporary => icon!("box"),
    };
    let location_label = move || {
        SharedString::from(match location.get() {
            Location::Temporary => {
                copy::text("Temporary session", "临时会话", "暫時工作階段").to_owned()
            }
            Location::Worktree => workspace_name()
                .map(|name| {
                    format!(
                        "{name} · {}",
                        copy::text("Worktree", "Worktree", "Worktree")
                    )
                })
                .unwrap_or_else(|| {
                    copy::text("New worktree", "新建 Worktree", "新增 Worktree").to_owned()
                }),
            Location::Workspace => workspace_name()
                .unwrap_or_else(|| copy::text("Choose project", "选择项目", "選擇專案").to_owned()),
        })
    };
    let eligible_filing_choices = computed(move || {
        let loc = location.get();
        if loc == Location::Temporary {
            return Vec::new();
        }
        let selected_workspace = workspaces.with(|choices| {
            workspace.with(|selected| {
                choices
                    .iter()
                    .find(|choice| selected.as_ref() == Some(&choice.id))
                    .cloned()
            })
        });
        let Some(selected) = selected_workspace else {
            return Vec::new();
        };
        filing_choices.with(|choices| {
            choices
                .iter()
                .filter(|choice| {
                    choice.project_id == selected.project_id
                        && match loc {
                            Location::Workspace => choice
                                .workspace_id
                                .as_deref()
                                .is_none_or(|ws| ws == selected.id),
                            Location::Worktree => {
                                !choice.target.is_group() && choice.workspace_id.is_none()
                            }
                            Location::Temporary => false,
                        }
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let active_filing_target = computed(move || {
        let target = filing_target.get()?;
        eligible_filing_choices.with(|choices| {
            choices
                .iter()
                .any(|choice| choice.target == target)
                .then_some(target)
        })
    });
    let filing_icon = move || {
        if active_filing_target.with(|target| {
            target
                .as_ref()
                .is_some_and(NewSessionFilingTarget::is_group)
        }) {
            icon!("layers")
        } else {
            icon!("folder")
        }
    };
    let filing_label = move || {
        SharedString::from(
            active_filing_target
                .get()
                .and_then(|target| {
                    eligible_filing_choices.with(|choices| {
                        choices
                            .iter()
                            .find(|choice| choice.target == target)
                            .map(|choice| choice.label.clone())
                    })
                })
                .unwrap_or_else(|| {
                    copy::text("Project root", "项目根目录", "專案根目錄").to_owned()
                }),
        )
    };
    let prompt = host.prompt;
    let branch = host.worktree_branch;
    let attachments = host.attachments;
    let can_create = move || {
        !busy.get()
            && runtime_summary
                .with(|summary| summary.as_ref().is_some_and(|summary| summary.available))
            && match location.get() {
                Location::Temporary => true,
                Location::Workspace => workspace.with(Option::is_some),
                Location::Worktree => {
                    workspace.with(Option::is_some) && branch.with(|name| !name.trim().is_empty())
                }
            }
    };
    let create = {
        let host = host.clone();
        move || {
            dismiss_keyboard();
            match location.get_untracked() {
                Location::Workspace => (host.on_create)(),
                Location::Worktree => (host.on_create_worktree)(),
                Location::Temporary => (host.on_create_temporary)(),
            }
        }
    };
    let on_remove_attachment = host.on_remove_attachment.clone();
    let mode = host.mode;
    let bot_host = host.bot.clone();
    let bot_room_host = host.bot_room.clone();
    let bot_enabled_sig = bot_host.as_ref().map(|b| b.enabled);
    let room_enabled_sig = bot_room_host.as_ref().map(|r| r.enabled);
    let room_bots_sig = bot_room_host.as_ref().map(|r| r.available_bots);
    let bot_available = move || bot_enabled_sig.is_some_and(|enabled| enabled.get());
    let room_available = move || {
        room_enabled_sig.is_some_and(|enabled| enabled.get())
            && room_bots_sig.is_some_and(|bots| bots.with(|list| !list.is_empty()))
    };
    let effective_mode = move || match mode.get() {
        NewSessionMode::Bot if bot_available() => NewSessionMode::Bot,
        NewSessionMode::Group if room_available() => NewSessionMode::Group,
        _ => NewSessionMode::Session,
    };
    {
        let create_hotkey = create.clone();
        on_key_with(
            "mod+enter",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                let is_session = untracked(effective_mode) == NewSessionMode::Session;
                if is_session && untracked(can_create) {
                    create_hotkey();
                }
            },
        );
    }
    let runtime_for_bot_summary = runtime_summary;
    let on_open_runtime_bot = runtime.on_open.clone();

    crate::motion::bind_subpage_enter(view())
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .px_safe_area()
        .pb_keyboard()
        .child(when(
            move || effective_mode() == NewSessionMode::Session,
            {
                let host = host.clone();
                let on_open_runtime = on_open_runtime.clone();
                let on_open_runtime_hero = on_open_runtime_hero.clone();
                let on_command_query = on_command_query.clone();
                let on_mention_query = on_mention_query.clone();
                let on_skill_query = on_skill_query.clone();
                let on_arm_entry = on_arm_entry.clone();
                let on_remove_attachment = on_remove_attachment.clone();
                let create = create.clone();
                move || {
                    let host = host.clone();
                    let on_open_runtime = on_open_runtime.clone();
                    let on_open_runtime_hero = on_open_runtime_hero.clone();
                    let on_command_query = on_command_query.clone();
                    let on_mention_query = on_mention_query.clone();
                    let on_skill_query = on_skill_query.clone();
                    let on_arm_entry = on_arm_entry.clone();
                    let on_remove_attachment = on_remove_attachment.clone();
                    let create = create.clone();
                    let location_pill = selector_pill(
                        copy::text("Choose workspace", "选择工作区", "選擇工作區"),
                        None,
                        location_icon,
                        location_label,
                        move || {
                            dismiss_keyboard();
                            picker.set(Some(Picker::Location));
                        },
                    );
                    let filing_pill = when(
                        move || !eligible_filing_choices.with(Vec::is_empty),
                        move || {
                            selector_pill(
                                copy::text(
                                    "Folder or group this session is filed under",
                                    "会话所属文件夹或会话组",
                                    "會話所屬資料夾或會話組",
                                ),
                                Some("new-session-filing-trigger"),
                                filing_icon,
                                filing_label,
                                move || {
                                    dismiss_keyboard();
                                    picker.set(Some(Picker::Filing));
                                },
                            )
                        },
                    );
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex_col()
                        .child(canvas(
                            runtime_summary,
                            move || busy.get() || runtime_busy.get(),
                            move || {
                                dismiss_keyboard();
                                runtime_panel.set(RuntimePanel::Model);
                                on_open_runtime_hero();
                            },
                            location_pill,
                            filing_pill,
                        ))
                        .child(session::composer_palettes(
                            prompt,
                            commands,
                            commands_status,
                            mentions,
                            mentions_status,
                            skills,
                            skills_status,
                            on_command_query.clone(),
                            on_mention_query.clone(),
                            on_skill_query.clone(),
                            on_arm_entry,
                        ))
                        .child(
                            crate::layout::centered_column(crate::layout::PROSE_MAX_WIDTH)
                                .flex_shrink_0()
                                .gap(px(theme::SPACING_SM))
                                .px(px(theme::SPACING_MD))
                                .pb(px(theme::SPACING_SM))
                                .child(when(
                                    move || error.with(Option::is_some),
                                    move || {
                                        text(move || error.get().unwrap_or_default())
                                            .px(px(theme::SPACING_SM))
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::accent_red)
                                    },
                                ))
                                .child(when(
                                    move || location.get() == Location::Worktree,
                                    move || {
                                        // A new worktree is a branch of the chosen project:
                                        // its name is asked for where the message is written.
                                        surface::card()
                                            .p(px(theme::SPACING_SM))
                                            .gap(px(theme::SPACING_SM))
                                            .child(field::text_field_well(
                                                branch,
                                                copy::text("Branch name", "分支名", "分支名稱"),
                                            ))
                                            .child(field::text_field_well(
                                                host.base_ref,
                                                copy::text(
                                                    "Base ref (optional)",
                                                    "基准引用（可选）",
                                                    "基準參照（選填）",
                                                ),
                                            ))
                                    },
                                ))
                                .child(
                                    compose::card()
                                        .child({
                                            let prompt_tokens = computed(move || {
                                                let text = prompt.get();
                                                crate::ui::inline_token::scan_inline_tokens(
                                                    &text,
                                                    &[],
                                                    true,
                                                    false,
                                                )
                                                .into_iter()
                                                .enumerate()
                                                .collect::<Vec<_>>()
                                            });
                                            when(
                                                move || {
                                                    !attachments.with(Vec::is_empty)
                                                        || !prompt_tokens.with(Vec::is_empty)
                                                },
                                                move || {
                                                    let on_remove = on_remove_attachment.clone();
                                                    compose::chips()
                                                        .child(each(
                                                            move || attachments.get(),
                                                            |attachment| attachment.id.clone(),
                                                            move |attachment, _| {
                                                                let on_remove = on_remove.clone();
                                                                let (kind, file_icon_kind) =
                                                                    attachment.with_untracked(
                                                                        |item| {
                                                                            let kind = crate::ui::inline_token::classify_attachment_item(
                                                                                &item.mime_type,
                                                                                &item.label,
                                                                                &item.uri,
                                                                            );
                                                                            let file_icon_kind = (kind
                                                                                == crate::ui::inline_token::InlineTokenKind::File)
                                                                                .then(|| {
                                                                                    crate::ui::inline_token::resolve_file_icon_kind(
                                                                                        Some(&item.uri),
                                                                                        Some(&item.label),
                                                                                    )
                                                                                })
                                                                                .flatten();
                                                                            (kind, file_icon_kind)
                                                                        },
                                                                    );
                                                                compose::typed_chip(
                                                                    kind,
                                                                    None,
                                                                    None,
                                                                    file_icon_kind,
                                                                    move || {
                                                                        SharedString::from(
                                                                            attachment.with(
                                                                                |item| {
                                                                                    item.label
                                                                                        .clone()
                                                                                },
                                                                            ),
                                                                        )
                                                                    },
                                                                    None,
                                                                    move || {
                                                                        on_remove(
                                                                            &attachment
                                                                                .with_untracked(
                                                                                    |item| {
                                                                                        item.id
                                                                                            .clone()
                                                                                    },
                                                                                ),
                                                                        )
                                                                    },
                                                                )
                                                            },
                                                        ))
                                                        .child(each(
                                                            move || prompt_tokens.get(),
                                                            |(idx, span)| {
                                                                format!(
                                                                    "{}:{}:{}:{}",
                                                                    idx,
                                                                    span.range.start,
                                                                    span.range.end,
                                                                    span.token.raw
                                                                )
                                                            },
                                                            move |entry, _| {
                                                                let (
                                                                    kind,
                                                                    agent_identity,
                                                                    file_icon_kind,
                                                                ) = entry.with_untracked(
                                                                    |(_, s)| {
                                                                        let file_icon_kind = (s
                                                                            .token
                                                                            .kind
                                                                            == crate::ui::inline_token::InlineTokenKind::File)
                                                                            .then(|| {
                                                                                crate::ui::inline_token::resolve_file_icon_kind(
                                                                                    Some(&s.token.target),
                                                                                    Some(&s.token.label),
                                                                                )
                                                                            })
                                                                            .flatten();
                                                                        (
                                                                            s.token.kind,
                                                                            s.token
                                                                                .agent_identity
                                                                                .clone(),
                                                                            file_icon_kind,
                                                                        )
                                                                    },
                                                                );
                                                                compose::typed_chip(
                                                                    kind,
                                                                    agent_identity,
                                                                    None,
                                                                    file_icon_kind,
                                                                    move || {
                                                                        SharedString::from(
                                                                            entry.with(|(_, s)| {
                                                                                s.token
                                                                                    .label
                                                                                    .clone()
                                                                            }),
                                                                        )
                                                                    },
                                                                    None,
                                                                    move || {
                                                                        let (range, raw) = entry
                                                                            .with_untracked(
                                                                                |(_, s)| {
                                                                                    (
                                                                                        s.range
                                                                                            .clone(),
                                                                                        s.token
                                                                                            .raw
                                                                                            .clone(),
                                                                                    )
                                                                                },
                                                                            );
                                                                        prompt.update(|text| {
                                                                            let remove_range = if range
                                                                                .end
                                                                                <= text.len()
                                                                                && text
                                                                                    .is_char_boundary(
                                                                                        range.start,
                                                                                    )
                                                                                && text
                                                                                    .is_char_boundary(
                                                                                        range.end,
                                                                                    )
                                                                                && text
                                                                                    [range.clone()]
                                                                                    == raw
                                                                            {
                                                                                Some(range)
                                                                            } else {
                                                                                text.find(&raw).map(
                                                                                    |s| {
                                                                                        s..s
                                                                                            + raw
                                                                                                .len()
                                                                                    },
                                                                                )
                                                                            };
                                                                            if let Some(mut span) =
                                                                                remove_range
                                                                            {
                                                                                if span.end
                                                                                    < text.len()
                                                                                    && text
                                                                                        .as_bytes()
                                                                                        [span.end]
                                                                                        == b' '
                                                                                {
                                                                                    span.end += 1;
                                                                                } else if span.start
                                                                                    > 0
                                                                                    && text
                                                                                        .as_bytes()
                                                                                        [span.start
                                                                                            - 1]
                                                                                        == b' '
                                                                                {
                                                                                    span.start -= 1;
                                                                                }
                                                                                text.replace_range(
                                                                                    span, "",
                                                                                );
                                                                            }
                                                                        });
                                                                    },
                                                                )
                                                            },
                                                        ))
                                                },
                                            )
                                        })
                                        .child({
                                            let on_command_query = on_command_query.clone();
                                            let on_mention_query = on_mention_query.clone();
                                            let on_skill_query = on_skill_query.clone();
                                            compose::field(
                                                prompt,
                                                compose::placeholder(),
                                                move |text: &str| {
                                                    session::trigger_composer_palettes(
                                                        text,
                                                        commands,
                                                        commands_status,
                                                        mentions,
                                                        mentions_status,
                                                        skills,
                                                        skills_status,
                                                        &on_command_query,
                                                        &on_mention_query,
                                                        &on_skill_query,
                                                    );
                                                },
                                            )
                                        })
                                        .child(
                                            compose::controls()
                                                .child(compose::add_button(
                                                    copy::text(
                                                        "Attach a file",
                                                        "添加附件",
                                                        "新增附件",
                                                    ),
                                                    move || {
                                                        dismiss_keyboard();
                                                        picker.set(Some(Picker::Attachment));
                                                    },
                                                ))
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_row()
                                                        .items_center()
                                                        .overflow_hidden()
                                                        .child(session::runtime_trigger(
                                                            runtime_summary,
                                                            move || {
                                                                busy.get() || runtime_busy.get()
                                                            },
                                                            move || {
                                                                dismiss_keyboard();
                                                                runtime_panel
                                                                    .set(RuntimePanel::Model);
                                                                on_open_runtime();
                                                            },
                                                        )),
                                                )
                                                .child(compose::send_button(
                                                    icon!("send"),
                                                    copy::text("Create", "创建", "建立"),
                                                    can_create,
                                                    create,
                                                )),
                                        ),
                                ),
                        )
                }
            },
        ))
        .child(when(
            move || effective_mode() == NewSessionMode::Bot,
            {
                let bot_host = bot_host.clone();
                let on_open_runtime_bot = on_open_runtime_bot.clone();
                move || {
                    let on_open_runtime_bot = on_open_runtime_bot.clone();
                    if let Some(bot) = bot_host.clone() {
                        new_bot_form(
                            bot,
                            workspaces,
                            runtime_for_bot_summary,
                            runtime_busy,
                            move || {
                                dismiss_keyboard();
                                runtime_panel.set(RuntimePanel::Model);
                                on_open_runtime_bot();
                            },
                        )
                        .into_element()
                    } else {
                        view().into_element()
                    }
                }
            },
        ))
        .child(when(
            move || effective_mode() == NewSessionMode::Group,
            {
                let bot_room_host = bot_room_host.clone();
                move || {
                    if let Some(room) = bot_room_host.clone() {
                        new_bot_room_form(room).into_element()
                    } else {
                        view().into_element()
                    }
                }
            },
        ))
        .child(when(
            move || keyboard_height().0 == 0.0,
            || view().h(safe_area().bottom),
        ))
        .child(choice_sheet(
            picker,
            Picker::Location,
            copy::text("Workspace", "工作区", "工作區"),
            view()
                .w_full()
                .gap(px(theme::SPACING_MD))
                .child(when(
                    move || !workspaces.with(Vec::is_empty),
                    move || {
                        let on_command_query = on_command_query.clone();
                        let on_mention_query = on_mention_query.clone();
                        let on_skill_query = on_skill_query.clone();
                        chrome::sheet_card().child(choice_list(
                            workspaces,
                            icon!("folder"),
                            |choice: &WorkspaceChoice| choice.id.clone(),
                            |choice: &WorkspaceChoice| (choice.name.clone(), choice.detail.clone()),
                            move |id| {
                                location.get() == Location::Workspace
                                    && workspace.with(|selected| selected.as_deref() == Some(id))
                            },
                            move |id| {
                                workspace.set(Some(id.to_owned()));
                                location.set(Location::Workspace);
                                let still_valid =
                                    filing_target.get_untracked().is_some_and(|target| {
                                        workspaces.with_untracked(|choices| {
                                            choices.iter().find(|choice| choice.id == id).is_some_and(
                                                |selected| {
                                                    filing_choices.with_untracked(|items| {
                                                        items.iter().any(|item| {
                                                            item.target == target
                                                                && item.project_id
                                                                    == selected.project_id
                                                                && item
                                                                    .workspace_id
                                                                    .as_deref()
                                                                    .is_none_or(|ws| {
                                                                        ws == selected.id
                                                                    })
                                                        })
                                                    })
                                                },
                                            )
                                        })
                                    });
                                if !still_valid {
                                    filing_target.set(None);
                                }
                                picker.set(None);
                                let text = prompt.get_untracked();
                                session::trigger_composer_palettes(
                                    &text,
                                    commands,
                                    commands_status,
                                    mentions,
                                    mentions_status,
                                    skills,
                                    skills_status,
                                    &on_command_query,
                                    &on_mention_query,
                                    &on_skill_query,
                                );
                            },
                        ))
                    },
                ))
                .child(
                    chrome::sheet_card()
                        .child(
                            surface::row_captioned(
                                icon!("git-branch"),
                                copy::text("New worktree", "新建 Worktree", "新增 Worktree"),
                                copy::text(
                                    "A new branch of the chosen project",
                                    "基于所选项目新开一个分支",
                                    "基於所選專案新開一個分支",
                                ),
                                move || {
                                    location.set(Location::Worktree);
                                    let still_valid =
                                        filing_target.get_untracked().is_some_and(|target| {
                                            !target.is_group()
                                                && filing_choices.with_untracked(|items| {
                                                    items.iter().any(|item| {
                                                        item.target == target
                                                            && item.workspace_id.is_none()
                                                    })
                                                })
                                        });
                                    if !still_valid {
                                        filing_target.set(None);
                                    }
                                    picker.set(None);
                                },
                            )
                            .child(chosen_mark(move || location.get() == Location::Worktree)),
                        )
                        .child(surface::row_divider())
                        .child(
                            surface::row_captioned(
                                icon!("box"),
                                copy::text("Temporary session", "临时会话", "暫時工作階段"),
                                copy::text(
                                    "A scratch directory, outside any project",
                                    "使用临时目录，不属于任何项目",
                                    "使用暫存目錄，不屬於任何專案",
                                ),
                                move || {
                                    location.set(Location::Temporary);
                                    filing_target.set(None);
                                    picker.set(None);
                                },
                            )
                            .child(chosen_mark(move || location.get() == Location::Temporary)),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .gap(px(theme::SPACING_SM))
                        .child(surface::group_label(copy::text(
                            "Session title",
                            "会话标题",
                            "工作階段標題",
                        )))
                        .child(field::text_field_well(
                            host.title,
                            copy::text("Title (optional)", "标题（可选）", "標題（選填）"),
                        )),
                ),
        ))
        .child(choice_sheet(
            picker,
            Picker::Filing,
            copy::text("Folder or group", "文件夹或会话组", "資料夾或會話組"),
            chrome::sheet_card()
                .child(
                    surface::row(
                        icon!("folder"),
                        copy::text("Project root", "项目根目录", "專案根目錄"),
                        move || {
                            filing_target.set(None);
                            picker.set(None);
                        },
                    )
                    .border_b_1()
                    .border_b_color(theme::hairline)
                    .child(chosen_mark(move || {
                        active_filing_target.with(Option::is_none)
                    })),
                )
                .child(each(
                    move || eligible_filing_choices.get(),
                    |choice| {
                        format!(
                            "{}:{}:{}",
                            if choice.target.is_group() { "g" } else { "f" },
                            choice.target.id(),
                            choice.depth
                        )
                    },
                    move |choice, _| {
                        let (target, depth) =
                            choice.with_untracked(|item| (item.target.clone(), item.depth));
                        let row_icon = if target.is_group() {
                            icon!("layers")
                        } else {
                            icon!("folder")
                        };
                        let target_for_mark = target.clone();
                        let target_for_select = target;
                        surface::row(
                            row_icon,
                            move || SharedString::from(choice.with(|item| item.label.clone())),
                            move || {
                                filing_target.set(Some(target_for_select.clone()));
                                picker.set(None);
                            },
                        )
                        .pl(px(surface::ROW_INSET + (depth.min(6) as f32) * 14.0))
                        .border_b_1()
                        .border_b_color(theme::hairline)
                        .child(chosen_mark(move || {
                            active_filing_target
                                .with(|selected| selected.as_ref() == Some(&target_for_mark))
                        }))
                    },
                )),
        ))
        .child(session::runtime_sheet(runtime, runtime_panel))
        .child(choice_sheet(
            picker,
            Picker::Attachment,
            copy::text("Add attachment", "添加附件", "新增附件"),
            chrome::sheet_card()
                .child(surface::row_captioned(
                    icon!("image"),
                    copy::text("Image", "图片", "圖片"),
                    copy::text(
                        "Scaled down before it is sent",
                        "发送前会先缩放",
                        "傳送前會先縮放",
                    ),
                    move || {
                        picker.set(None);
                        (host.on_attach_image)();
                    },
                ))
                .child(surface::row_divider())
                .child(surface::row_captioned(
                    icon!("file-plus"),
                    copy::text("File", "文件", "檔案"),
                    copy::text(
                        "Sent as it is, up to 8 MB",
                        "原样发送，最大 8 MB",
                        "原樣傳送，最大 8 MB",
                    ),
                    move || {
                        picker.set(None);
                        (host.on_attach_file)();
                    },
                )),
        ))
}

/// Floating segmented creation mode switcher mounted directly in the
/// conversation header's center pill slot (replacing the single static
/// "New session" title pill whenever Bot or Group creation is enabled).
pub fn creation_mode_switcher(
    mode: Signal<NewSessionMode>,
    bot_available: impl Fn() -> bool + Copy + 'static,
    room_available: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let effective_mode = move || match mode.get() {
        NewSessionMode::Bot if bot_available() => NewSessionMode::Bot,
        NewSessionMode::Group if room_available() => NewSessionMode::Group,
        _ => NewSessionMode::Session,
    };

    view()
        .test_id("new-creation-mode-switcher")
        .max_w(relative(1.0))
        .h(px(theme::COMPACT_CONTROL + 2.0))
        .p(px(3.0))
        .rounded_full()
        .bg(theme::header_pane)
        .shadow(theme::floating_pane_shadow())
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(mode_segment(
            "new-creation-mode-session",
            icon!("message-square"),
            move || {
                SharedString::from(if room_available() {
                    copy::text("Session", "会话", "會話")
                } else {
                    copy::text("New session", "新建会话", "新增工作階段")
                })
            },
            room_available,
            move || effective_mode() == NewSessionMode::Session,
            move || {
                dismiss_keyboard();
                crate::motion::tick();
                mode.set(NewSessionMode::Session);
            },
        ))
        .child(when(bot_available, move || {
            mode_segment(
                "new-creation-mode-bot",
                icon!("bot"),
                move || {
                    SharedString::from(if room_available() {
                        copy::text("Bot", "Bot", "Bot")
                    } else {
                        copy::text("New Bot", "新建 Bot", "新增 Bot")
                    })
                },
                room_available,
                move || effective_mode() == NewSessionMode::Bot,
                move || {
                    dismiss_keyboard();
                    crate::motion::tick();
                    mode.set(NewSessionMode::Bot);
                },
            )
        }))
        .child(when(room_available, move || {
            mode_segment(
                "new-creation-mode-group",
                icon!("group"),
                move || SharedString::from(copy::text("Group", "群聊", "群聊")),
                room_available,
                move || effective_mode() == NewSessionMode::Group,
                move || {
                    dismiss_keyboard();
                    crate::motion::tick();
                    mode.set(NewSessionMode::Group);
                },
            )
        }))
}

/// One segment pill inside the floating top-header creation switcher.
fn mode_segment(
    test_id_str: &'static str,
    row_icon: ImageSrc,
    label: impl Fn() -> SharedString + Copy + 'static,
    compact: impl Fn() -> bool + Copy + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id_str)
        .accessibility_label(label)
        .h_full()
        .px(move || px(if compact() { 9.0 } else { 11.0 }))
        .rounded_full()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(move || px(if compact() { 4.0 } else { 5.0 }))
        .bg(move || {
            if active() {
                theme::fill_strong()
            } else {
                transparent_black()
            }
        })
        .active(|style| style.opacity(0.72))
        .on_press(on_press)
        .child(
            svg(row_icon)
                .size(move || px(if compact() { 12.5 } else { 13.0 }))
                .flex_shrink_0()
                .text_color(move || {
                    if active() {
                        theme::foreground()
                    } else {
                        theme::text_secondary()
                    }
                }),
        )
        .child(
            text(label)
                .truncate()
                .text_size(move || px(if compact() { 12.5 } else { 13.0 }))
                .style_when(active, |style| style.font_weight(FontWeight::SEMIBOLD))
                .text_color(move || {
                    if active() {
                        theme::foreground()
                    } else {
                        theme::text_secondary()
                    }
                }),
        )
}

/// Compact selectable chip used in the New Bot form for reply style, autonomy,
/// and optional project access.
fn bot_option_chip(
    test_id_str: String,
    label: String,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(&test_id_str)
        .h(px(32.0))
        .px(px(12.0))
        .rounded_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .bg(move || {
            if active() {
                theme::tint(theme::primary())
            } else {
                theme::fill()
            }
        })
        .border_1()
        .border_color(move || {
            if active() {
                theme::primary().opacity(0.45)
            } else {
                transparent_black()
            }
        })
        .active(|style| style.opacity(0.72))
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(theme::font_caption()))
                .style_when(active, |style| style.font_weight(FontWeight::MEDIUM))
                .text_color(move || {
                    if active() {
                        theme::primary()
                    } else {
                        theme::text_secondary()
                    }
                }),
        )
}

/// Mobile-native Create Bot form rendered inside the unified creation screen
/// when `NewSessionMode::Bot` is selected.
fn new_bot_form(
    bot: NewBotHost,
    workspaces: Signal<Vec<WorkspaceChoice>>,
    runtime_summary: Signal<Option<RuntimeSummaryView>>,
    runtime_busy: Signal<bool>,
    on_open_runtime: impl Fn() + 'static,
) -> impl IntoElement {
    let presets = Rc::new(bot.presets.clone());
    let colors = Rc::new(bot.colors.clone());
    let selected_preset = bot.selected_preset_id;
    let selected_color = bot.selected_color_id;
    let render_preview = bot.render_preview_svg.clone();
    let name = bot.name;
    let description = bot.description;
    let reply_style = bot.reply_style;
    let autonomy = bot.autonomy;
    let allowed_projects = bot.allowed_project_ids;
    let busy = bot.busy;
    let error = bot.error;
    let on_create = bot.on_create.clone();

    let touch_lock = crate::screens::session::pager::track_horizontal_scroll();
    let scroll_lock = crate::screens::session::pager::track_horizontal_scroll();

    // Deduplicated project list derived from workspaces for optional project grants.
    let unique_projects = computed(move || {
        workspaces.with(|list| {
            let mut seen = std::collections::BTreeSet::new();
            let mut out = Vec::new();
            for ws in list {
                if seen.insert(ws.project_id.clone()) {
                    out.push((ws.project_id.clone(), ws.name.clone()));
                }
            }
            out
        })
    });

    let can_submit = move || {
        !busy.get()
            && name.with(|n| !n.trim().is_empty())
            && runtime_summary.with(|s| s.as_ref().is_some_and(|summary| summary.available))
    };

    let presets_for_caption = presets.clone();
    let presets_for_strip = presets.clone();
    let colors_for_strip = colors.clone();

    view()
        .test_id("new-bot-form")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .px(px(theme::SPACING_MD))
                        .pt(move || {
                            px(safe_area().top.0 + theme::HEADER_HEIGHT + theme::SPACING_SM)
                        })
                        .pb(px(theme::SPACING_XL))
                        .gap(px(theme::SPACING_MD))
                        // 1. Live Bot Avatar Preview + Silhouette Strip + Color Swatches
                        .child(
                            surface::card()
                                .p(px(theme::SPACING_MD))
                                .gap(px(theme::SPACING_MD))
                                .items_center()
                                .child(
                                    view()
                                        .size(px(96.0))
                                        .rounded(px(26.0))
                                        .bg(theme::block_surface)
                                        .items_center()
                                        .justify_center()
                                        .child(dynamic(move || {
                                            let preset = selected_preset.get();
                                            let color = selected_color.get();
                                            let markup = render_preview(&preset, &color);
                                            if markup.is_empty() {
                                                svg(icon!("bot"))
                                                    .size(px(48.0))
                                                    .text_color(theme::text_secondary)
                                                    .into_element()
                                            } else {
                                                image(ImageSrc::svg_markup(&markup))
                                                    .size(px(78.0))
                                                    .rounded(px(18.0))
                                                    .into_element()
                                            }
                                        })),
                                )
                                .child(
                                    text(move || {
                                        let pid = selected_preset.get();
                                        presets_for_caption
                                            .iter()
                                            .find(|p| p.id == pid)
                                            .map(|p| {
                                                if p.traits.is_empty() {
                                                    p.name.clone()
                                                } else {
                                                    format!("{} · {}", p.name, p.traits)
                                                }
                                            })
                                            .unwrap_or_default()
                                    })
                                    .text_center()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary),
                                )
                                .child(when(
                                    {
                                        let presets = presets_for_strip.clone();
                                        move || !presets.is_empty()
                                    },
                                    move || {
                                        let presets = presets_for_strip.clone();
                                        scroll()
                                            .horizontal()
                                            .scrollbar(false)
                                            .fading_edge_length(|| {
                                                nsh_core::FadingEdge::both(px(16.0))
                                            })
                                            .w_full()
                                            .on_touch(move |event: &TouchEvent| match event.phase {
                                                TouchPhase::Start => touch_lock.set_active(true),
                                                TouchPhase::End | TouchPhase::Cancel => {
                                                    touch_lock.set_active(false)
                                                }
                                                TouchPhase::Move => {}
                                            })
                                            .on_scroll_drag_start(move |_: &Point<Points>| {
                                                scroll_lock.set_active(true)
                                            })
                                            .on_scroll_drag_end(move |_: &Point<Points>| {
                                                scroll_lock.set_active(false)
                                            })
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .py(px(2.0))
                                                    .children(presets.iter().map(|preset| {
                                                        let pid = preset.id.clone();
                                                        let pid_check = pid.clone();
                                                        let pid_border = pid.clone();
                                                        let default_color =
                                                            preset.default_color_id.clone();
                                                        let svg_markup = preset.preview_svg.clone();
                                                        let label = preset.name.clone();
                                                        let test_id_str =
                                                            format!("new-bot-preset-{pid}");
                                                        button()
                                                            .test_id(&test_id_str)
                                                            .accessibility_label(label)
                                                            .size(px(50.0))
                                                            .flex_shrink_0()
                                                            .rounded(px(15.0))
                                                            .items_center()
                                                            .justify_center()
                                                            .bg(move || {
                                                                if selected_preset
                                                                    .with(|cur| cur == &pid_check)
                                                                {
                                                                    theme::tint(theme::primary())
                                                                } else {
                                                                    theme::block_surface()
                                                                }
                                                            })
                                                            .border(px(1.5))
                                                            .border_color(move || {
                                                                if selected_preset
                                                                    .with(|cur| cur == &pid_border)
                                                                {
                                                                    theme::primary()
                                                                } else {
                                                                    theme::border_subtle()
                                                                }
                                                            })
                                                            .active(|style| style.opacity(0.7))
                                                            .on_press(move || {
                                                                crate::motion::tick();
                                                                selected_preset.set(pid.clone());
                                                                if !default_color.is_empty() {
                                                                    selected_color
                                                                        .set(default_color.clone());
                                                                }
                                                            })
                                                            .child(
                                                                image(ImageSrc::svg_markup(
                                                                    &svg_markup,
                                                                ))
                                                                .size(px(38.0))
                                                                .rounded(px(10.0)),
                                                            )
                                                    })),
                                            )
                                    },
                                ))
                                .child(when(
                                    {
                                        let colors = colors_for_strip.clone();
                                        move || !colors.is_empty()
                                    },
                                    move || {
                                        let colors = colors_for_strip.clone();
                                        view()
                                            .w_full()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(10.0))
                                            .children(colors.iter().map(|color| {
                                                let cid = color.id.clone();
                                                let cid_check = cid.clone();
                                                let hex = color.hex;
                                                let label = color.label.clone();
                                                let test_id_str = format!("new-bot-color-{cid}");
                                                button()
                                                    .test_id(&test_id_str)
                                                    .accessibility_label(label)
                                                    .size(px(26.0))
                                                    .rounded_full()
                                                    .items_center()
                                                    .justify_center()
                                                    .bg(nsh_core::color::rgb(hex))
                                                    .border(px(2.0))
                                                    .border_color(move || {
                                                        if selected_color
                                                            .with(|cur| cur == &cid_check)
                                                        {
                                                            theme::foreground()
                                                        } else {
                                                            transparent_black()
                                                        }
                                                    })
                                                    .active(|style| style.opacity(0.75))
                                                    .on_press(move || {
                                                        crate::motion::tick();
                                                        selected_color.set(cid.clone());
                                                    })
                                            }))
                                    },
                                )),
                        )
                        // 2. Identity: Name & Role/Description
                        .child(
                            surface::card()
                                .p(px(theme::SPACING_MD))
                                .gap(px(theme::SPACING_SM))
                                .child(surface::group_label(copy::text(
                                    "Identity",
                                    "基础信息",
                                    "基本資訊",
                                )))
                                .child(
                                    field::text_field_well(
                                        name,
                                        copy::text("Bot name", "Bot 名称", "Bot 名稱"),
                                    )
                                    .test_id("new-bot-name-input"),
                                )
                                .child(
                                    field::text_field_well(
                                        description,
                                        copy::text(
                                            "Role or focus (optional)",
                                            "职责或定位（可选）",
                                            "職責或定位（選填）",
                                        ),
                                    )
                                    .test_id("new-bot-description-input"),
                                ),
                        )
                        // 3. Runtime, Reply Style & Autonomy
                        .child(
                            surface::card()
                                .p(px(theme::SPACING_MD))
                                .gap(px(theme::SPACING_MD))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_col()
                                        .gap(px(theme::SPACING_XS))
                                        .child(surface::group_label(copy::text(
                                            "Runtime",
                                            "运行引擎",
                                            "執行引擎",
                                        )))
                                        .child(
                                            button()
                                                .test_id("new-bot-runtime-trigger")
                                                .w_full()
                                                .min_h(px(42.0))
                                                .px(px(theme::SPACING_SM))
                                                .rounded(px(theme::RADIUS_CARD))
                                                .bg(theme::block_surface)
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(theme::SPACING_SM))
                                                .disabled(move || busy.get() || runtime_busy.get())
                                                .active(|style| style.opacity(0.7))
                                                .on_press(on_open_runtime)
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(dynamic(move || {
                                                            let mark = runtime_summary.with(|s| {
                                                                s.as_ref().map_or_else(
                                                                    || icon!("sparkles"),
                                                                    |summary| {
                                                                        session::agent_mark_svg(
                                                                            &summary.agent_id,
                                                                            &summary.agent,
                                                                            &summary.model_id,
                                                                        )
                                                                    },
                                                                )
                                                            });
                                                            svg(mark)
                                                                .size(px(16.0))
                                                                .flex_shrink_0()
                                                                .text_color(theme::foreground)
                                                        }))
                                                        .child(
                                                            text(move || {
                                                                runtime_summary.with(|s| {
                                                                    s.as_ref().map_or_else(
                                                                        || {
                                                                            copy::text(
                                                                                "Choose runtime",
                                                                                "选择运行引擎",
                                                                                "選擇執行引擎",
                                                                            )
                                                                            .to_owned()
                                                                        },
                                                                        |summary| {
                                                                            if summary
                                                                                .model
                                                                                .trim()
                                                                                .is_empty()
                                                                            {
                                                                                summary
                                                                                    .agent
                                                                                    .clone()
                                                                            } else {
                                                                                format!(
                                                                                    "{} · {}",
                                                                                    summary.agent,
                                                                                    summary.model
                                                                                )
                                                                            }
                                                                        },
                                                                    )
                                                                })
                                                            })
                                                            .flex_1()
                                                            .min_w(px(0.0))
                                                            .truncate()
                                                            .text_size(px(theme::font_detail()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme::foreground),
                                                        ),
                                                )
                                                .child(
                                                    svg(icon!("chevron-down"))
                                                        .size(px(13.0))
                                                        .flex_shrink_0()
                                                        .text_color(theme::text_muted),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_col()
                                        .gap(px(theme::SPACING_XS))
                                        .child(surface::group_label(copy::text(
                                            "Reply style",
                                            "回复风格",
                                            "回覆風格",
                                        )))
                                        .child(
                                            view()
                                                .w_full()
                                                .flex_row()
                                                .flex_wrap()
                                                .gap(px(6.0))
                                                .child(bot_option_chip(
                                                    "new-bot-style-concise".to_owned(),
                                                    copy::text("Concise", "简明直接", "簡明直接")
                                                        .to_owned(),
                                                    move || {
                                                        reply_style.get()
                                                            == NewBotReplyStyle::Concise
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        reply_style.set(NewBotReplyStyle::Concise);
                                                    },
                                                ))
                                                .child(bot_option_chip(
                                                    "new-bot-style-warm".to_owned(),
                                                    copy::text("Warm", "温和细致", "溫和細緻")
                                                        .to_owned(),
                                                    move || {
                                                        reply_style.get()
                                                            == NewBotReplyStyle::WarmDetailed
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        reply_style
                                                            .set(NewBotReplyStyle::WarmDetailed);
                                                    },
                                                ))
                                                .child(bot_option_chip(
                                                    "new-bot-style-bullets".to_owned(),
                                                    copy::text("Bullets", "要点分条", "要點分條")
                                                        .to_owned(),
                                                    move || {
                                                        reply_style.get()
                                                            == NewBotReplyStyle::BulletPoints
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        reply_style
                                                            .set(NewBotReplyStyle::BulletPoints);
                                                    },
                                                ))
                                                .child(bot_option_chip(
                                                    "new-bot-style-chatty".to_owned(),
                                                    copy::text("Chatty", "轻快分段", "輕快分段")
                                                        .to_owned(),
                                                    move || {
                                                        reply_style.get()
                                                            == NewBotReplyStyle::ChattyBurst
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        reply_style
                                                            .set(NewBotReplyStyle::ChattyBurst);
                                                    },
                                                )),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_col()
                                        .gap(px(theme::SPACING_XS))
                                        .child(surface::group_label(copy::text(
                                            "Autonomy",
                                            "自主权限",
                                            "自主權限",
                                        )))
                                        .child(
                                            view()
                                                .w_full()
                                                .flex_row()
                                                .flex_wrap()
                                                .gap(px(6.0))
                                                .child(bot_option_chip(
                                                    "new-bot-autonomy-cautious".to_owned(),
                                                    copy::text("Cautious", "谨慎确认", "謹慎確認")
                                                        .to_owned(),
                                                    move || {
                                                        autonomy.get() == NewBotAutonomy::Cautious
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        autonomy.set(NewBotAutonomy::Cautious);
                                                    },
                                                ))
                                                .child(bot_option_chip(
                                                    "new-bot-autonomy-standard".to_owned(),
                                                    copy::text("Standard", "标准工程", "標準工程")
                                                        .to_owned(),
                                                    move || {
                                                        autonomy.get()
                                                            == NewBotAutonomy::StandardEngineering
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        autonomy.set(
                                                            NewBotAutonomy::StandardEngineering,
                                                        );
                                                    },
                                                ))
                                                .child(bot_option_chip(
                                                    "new-bot-autonomy-high".to_owned(),
                                                    copy::text("High", "高度自主", "高度自主")
                                                        .to_owned(),
                                                    move || {
                                                        autonomy.get()
                                                            == NewBotAutonomy::HighAutonomy
                                                    },
                                                    move || {
                                                        crate::motion::tick();
                                                        autonomy.set(NewBotAutonomy::HighAutonomy);
                                                    },
                                                )),
                                        ),
                                ),
                        )
                        // 4. Optional Project Access Grants
                        .child(when(
                            move || !unique_projects.with(Vec::is_empty),
                            move || {
                                surface::card()
                                    .p(px(theme::SPACING_MD))
                                    .gap(px(theme::SPACING_SM))
                                    .child(surface::group_label(copy::text(
                                        "Project access (optional)",
                                        "授权访问项目（可选）",
                                        "授權存取專案（選填）",
                                    )))
                                    .child(
                                        view().w_full().flex_row().flex_wrap().gap(px(6.0)).child(
                                            each(
                                                move || unique_projects.get(),
                                                |(id, _)| id.clone(),
                                                move |entry, _| {
                                                    let (pid, pname) = entry.get_untracked();
                                                    let pid_check = pid.clone();
                                                    let pid_border = pid.clone();
                                                    let pid_text = pid.clone();
                                                    let pid_toggle = pid.clone();
                                                    let test_id_str =
                                                        format!("new-bot-project-{pid}");
                                                    button()
                                                        .test_id(&test_id_str)
                                                        .h(px(32.0))
                                                        .px(px(12.0))
                                                        .rounded_full()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .bg(move || {
                                                            if allowed_projects.with(|ids| {
                                                                ids.contains(&pid_check)
                                                            }) {
                                                                theme::tint(theme::primary())
                                                            } else {
                                                                theme::fill()
                                                            }
                                                        })
                                                        .border_1()
                                                        .border_color(move || {
                                                            if allowed_projects.with(|ids| {
                                                                ids.contains(&pid_border)
                                                            }) {
                                                                theme::primary().opacity(0.45)
                                                            } else {
                                                                transparent_black()
                                                            }
                                                        })
                                                        .active(|style| style.opacity(0.72))
                                                        .on_press(move || {
                                                            crate::motion::tick();
                                                            allowed_projects.update(|ids| {
                                                                if let Some(pos) =
                                                                    ids.iter().position(|id| {
                                                                        id == &pid_toggle
                                                                    })
                                                                {
                                                                    ids.remove(pos);
                                                                } else {
                                                                    ids.push(pid_toggle.clone());
                                                                }
                                                            });
                                                        })
                                                        .child(
                                                            text(pname)
                                                                .text_size(
                                                                    px(theme::font_caption()),
                                                                )
                                                                .text_color(move || {
                                                                    if allowed_projects.with(
                                                                        |ids| {
                                                                            ids.contains(&pid_text)
                                                                        },
                                                                    ) {
                                                                        theme::primary()
                                                                    } else {
                                                                        theme::text_secondary()
                                                                    }
                                                                }),
                                                        )
                                                },
                                            ),
                                        ),
                                    )
                            },
                        )),
                ),
        )
        // Sticky Create Bot CTA Footer
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .pb(px(theme::SPACING_SM))
                .gap(px(theme::SPACING_XS))
                .child(when(
                    move || error.with(Option::is_some),
                    move || {
                        text(move || error.get().unwrap_or_default())
                            .px(px(theme::SPACING_SM))
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_red)
                    },
                ))
                .child(
                    action::solid(
                        copy::text("Create Bot", "创建 Bot", "建立 Bot"),
                        move || {
                            dismiss_keyboard();
                            on_create();
                        },
                    )
                    .test_id("new-bot-submit")
                    .w_full()
                    .disabled(move || !can_submit()),
                ),
        )
}

/// Mobile-native Create Bot Group Chat (Bot Room) form rendered inside the
/// unified creation screen when `NewSessionMode::Group` is selected.
fn new_bot_room_form(room: NewBotRoomHost) -> impl IntoElement {
    let available_bots = room.available_bots;
    let title = room.title;
    let selected_ids = room.selected_bot_ids;
    let lead_id = room.lead_bot_id;
    let reply_mode = room.reply_mode;
    let busy = room.busy;
    let error = room.error;
    let render_avatar = room.render_avatar.clone();
    let on_create = room.on_create.clone();

    let selected_members = computed(move || {
        let chosen = selected_ids.get();
        available_bots.with(|all| {
            chosen
                .iter()
                .filter_map(|id| all.iter().find(|m| &m.bot_id == id).cloned())
                .collect::<Vec<_>>()
        })
    });
    let can_submit = move || !busy.get() && selected_ids.with(|ids| !ids.is_empty());

    view()
        .test_id("new-bot-room-form")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .px(px(theme::SPACING_MD))
                        .pt(move || {
                            px(safe_area().top.0 + theme::HEADER_HEIGHT + theme::SPACING_SM)
                        })
                        .pb(px(theme::SPACING_XL))
                        .gap(px(theme::SPACING_MD))
                        // 1. Live Stacked Group Avatar Preview + Group Name input
                        .child(
                            surface::card()
                                .p(px(theme::SPACING_MD))
                                .gap(px(theme::SPACING_MD))
                                .items_center()
                                .child(dynamic({
                                    let render_avatar = render_avatar.clone();
                                    move || {
                                        let members = selected_members.get();
                                        render_bot_room_avatar(
                                            &render_avatar,
                                            &members,
                                            72.0,
                                            theme::background_card(),
                                        )
                                    }
                                }))
                                .child(
                                    text(move || {
                                        let typed = title.get();
                                        if !typed.trim().is_empty() {
                                            return typed;
                                        }
                                        let names: Vec<String> = selected_members.with(|list| {
                                            list.iter().map(|m| m.name.clone()).collect()
                                        });
                                        if names.is_empty() {
                                            copy::text(
                                                "Select Bots below to start a group",
                                                "在下方选择 Bot 组建群聊",
                                                "在下方選擇 Bot 組建群聊",
                                            )
                                            .to_owned()
                                        } else {
                                            names.join("、")
                                        }
                                    })
                                    .text_center()
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary),
                                )
                                .child(
                                    view().w_full().child(
                                        field::text_field_well(
                                            title,
                                            copy::text(
                                                "Group name (optional)",
                                                "群聊名称（可选，留空按成员自动命名）",
                                                "群聊名稱（選填，留空依成員自動命名）",
                                            ),
                                        )
                                        .test_id("new-bot-room-title-input"),
                                    ),
                                ),
                        )
                        // 2. Member Bots multi-select + Lead selector
                        .child(
                            surface::card()
                                .p(px(theme::SPACING_MD))
                                .gap(px(theme::SPACING_SM))
                                .child(surface::group_label(copy::text(
                                    "Select member Bots",
                                    "选择群成员 Bot",
                                    "選擇群成員 Bot",
                                )))
                                .child(view().w_full().flex_col().child(each(
                                    move || available_bots.get(),
                                    |m| m.bot_id.clone(),
                                    {
                                        let render_avatar = render_avatar.clone();
                                        move |member: ReadSignal<BotRoomMemberView>, _| {
                                            let m = member.get_untracked();
                                            let bot_id = m.bot_id.clone();
                                            let check_id = bot_id.clone();
                                            let toggle_id = bot_id.clone();
                                            let lead_check_id = bot_id.clone();
                                            let lead_set_id = bot_id.clone();
                                            let lead_visible_id = bot_id.clone();
                                            let is_checked = computed(move || {
                                                selected_ids.with(|ids| ids.contains(&check_id))
                                            });
                                            let tid = format!("new-bot-room-member-{bot_id}");
                                            let lead_tid = format!("new-bot-room-lead-{bot_id}");
                                            let render_avatar = render_avatar.clone();
                                            view()
                                                .w_full()
                                                .min_h(px(52.0))
                                                .py(px(6.0))
                                                .border_b_1()
                                                .border_b_color(theme::hairline)
                                                .flex_row()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    button()
                                                        .test_id(&tid)
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(10.0))
                                                        .active(|s| s.opacity(0.7))
                                                        .on_press(move || {
                                                            crate::motion::tick();
                                                            selected_ids.update(|ids| {
                                                                if let Some(pos) = ids
                                                                    .iter()
                                                                    .position(|id| id == &toggle_id)
                                                                {
                                                                    ids.remove(pos);
                                                                } else {
                                                                    ids.push(toggle_id.clone());
                                                                }
                                                            });
                                                            let current_ids =
                                                                selected_ids.get_untracked();
                                                            let cur_lead = lead_id.get_untracked();
                                                            let lead_valid = cur_lead
                                                                .as_deref()
                                                                .is_some_and(|l| {
                                                                    current_ids
                                                                        .iter()
                                                                        .any(|id| id == l)
                                                                });
                                                            if !lead_valid {
                                                                lead_id.set(
                                                                    current_ids.first().cloned(),
                                                                );
                                                            }
                                                        })
                                                        .child(surface::check_mark(move || {
                                                            is_checked.get().then_some(true)
                                                        }))
                                                        .child(render_bot_avatar(
                                                            &render_avatar,
                                                            &bot_id,
                                                            m.avatar_svg.as_deref(),
                                                            30.0,
                                                            false,
                                                        ))
                                                        .child(
                                                            view()
                                                                .flex_1()
                                                                .min_w(px(0.0))
                                                                .flex_col()
                                                                .gap(px(1.0))
                                                                .child(
                                                                    text(m.name.clone())
                                                                        .truncate()
                                                                        .text_size(px(
                                                                            theme::font_detail(),
                                                                        ))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(
                                                                            theme::foreground,
                                                                        ),
                                                                )
                                                                .child(
                                                                    text(
                                                                        m.expression_label.clone(),
                                                                    )
                                                                    .truncate()
                                                                    .text_size(px(11.0))
                                                                    .text_color(theme::text_muted),
                                                                ),
                                                        ),
                                                )
                                                .child(when(
                                                    move || {
                                                        selected_ids.with(|ids| {
                                                            ids.contains(&lead_visible_id)
                                                        })
                                                    },
                                                    move || {
                                                        let lead_check_id = lead_check_id.clone();
                                                        let lead_check_text = lead_check_id.clone();
                                                        let lead_check_fg = lead_check_id.clone();
                                                        let lead_set_id = lead_set_id.clone();
                                                        button()
                                                            .test_id(&lead_tid)
                                                            .h(px(26.0))
                                                            .px(px(9.0))
                                                            .rounded_full()
                                                            .flex_shrink_0()
                                                            .items_center()
                                                            .justify_center()
                                                            .bg(move || {
                                                                if lead_id.with(|l| {
                                                                    l.as_deref()
                                                                        == Some(
                                                                            lead_check_id.as_str(),
                                                                        )
                                                                }) {
                                                                    theme::tint(theme::primary())
                                                                } else {
                                                                    theme::fill()
                                                                }
                                                            })
                                                            .active(|s| s.opacity(0.68))
                                                            .on_press(move || {
                                                                crate::motion::tick();
                                                                lead_id
                                                                    .set(Some(lead_set_id.clone()));
                                                            })
                                                            .child(
                                                                text(move || {
                                                                    if lead_id.with(|l| {
                                                                        l.as_deref()
                                                                            == Some(
                                                                                lead_check_text
                                                                                    .as_str(),
                                                                            )
                                                                    }) {
                                                                        copy::text(
                                                                            "Lead", "主控", "主控",
                                                                        )
                                                                    } else {
                                                                        copy::text(
                                                                            "Set lead",
                                                                            "设主控",
                                                                            "設主控",
                                                                        )
                                                                    }
                                                                })
                                                                .text_size(px(11.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(move || {
                                                                    if lead_id.with(|l| {
                                                                        l.as_deref()
                                                                            == Some(
                                                                                lead_check_fg
                                                                                    .as_str(),
                                                                            )
                                                                    }) {
                                                                        theme::primary()
                                                                    } else {
                                                                        theme::text_secondary()
                                                                    }
                                                                }),
                                                            )
                                                    },
                                                ))
                                        }
                                    },
                                ))),
                        )
                        // 3. Reply Mode
                        .child(
                            surface::card()
                                .p(px(theme::SPACING_MD))
                                .gap(px(theme::SPACING_SM))
                                .child(surface::group_label(copy::text(
                                    "Reply routing",
                                    "回复触发策略",
                                    "回覆觸發策略",
                                )))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .child(bot_option_chip(
                                            "new-bot-room-mode-default".to_owned(),
                                            BotRoomReplyModeView::DefaultBot.label().to_owned(),
                                            move || {
                                                reply_mode.get() == BotRoomReplyModeView::DefaultBot
                                            },
                                            move || {
                                                crate::motion::tick();
                                                reply_mode.set(BotRoomReplyModeView::DefaultBot);
                                            },
                                        ))
                                        .child(bot_option_chip(
                                            "new-bot-room-mode-all".to_owned(),
                                            BotRoomReplyModeView::All.label().to_owned(),
                                            move || reply_mode.get() == BotRoomReplyModeView::All,
                                            move || {
                                                crate::motion::tick();
                                                reply_mode.set(BotRoomReplyModeView::All);
                                            },
                                        ))
                                        .child(bot_option_chip(
                                            "new-bot-room-mode-mentions".to_owned(),
                                            BotRoomReplyModeView::MentionsOnly.label().to_owned(),
                                            move || {
                                                reply_mode.get()
                                                    == BotRoomReplyModeView::MentionsOnly
                                            },
                                            move || {
                                                crate::motion::tick();
                                                reply_mode.set(BotRoomReplyModeView::MentionsOnly);
                                            },
                                        )),
                                )
                                .child(
                                    text(move || reply_mode.get().description())
                                        .text_size(px(12.0))
                                        .text_color(theme::text_muted),
                                ),
                        ),
                ),
        )
        // Sticky Create Group CTA footer
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(theme::SPACING_XS))
                .pb(px(theme::SPACING_SM))
                .gap(px(theme::SPACING_XS))
                .child(when(
                    move || error.with(Option::is_some),
                    move || {
                        text(move || error.get().unwrap_or_default())
                            .px(px(theme::SPACING_SM))
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_red)
                    },
                ))
                .child(
                    action::solid(
                        copy::text("Create group chat", "创建群聊", "建立群聊"),
                        move || {
                            dismiss_keyboard();
                            on_create();
                        },
                    )
                    .test_id("new-bot-room-submit")
                    .w_full()
                    .disabled(move || !can_submit()),
                ),
        )
}

/// A compact pill trigger on the new-session hero answering where the session
/// runs (workspace/worktree) or where it is filed (root/folder/group).
fn selector_pill(
    accessibility_label: &'static str,
    test_id: Option<&'static str>,
    icon: impl Fn() -> ImageSrc + 'static,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let mut trigger = button()
        .accessibility_label(accessibility_label)
        .on_press(on_press)
        .h(px(34.0))
        .max_w(relative(1.0))
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .pl(px(12.0))
        .pr(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .bg(theme::background_card)
        .active(|style| style.opacity(0.65));
    if let Some(id) = test_id {
        trigger = trigger.test_id(id);
    }
    trigger
        .child(dynamic(move || {
            svg(icon())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme::text_secondary)
        }))
        .child(
            text(label)
                .min_w(px(0.0))
                .flex_shrink(1.0)
                .truncate()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        )
        .child(
            svg(icon!("chevron-down"))
                .size(px(11.0))
                .flex_shrink_0()
                .text_color(theme::text_muted),
        )
}

/// Where the messages will be: the centered Vibex lockup, the slogan naming the
/// chosen Agent (tapping its logo opens Session settings), and the workspace and
/// filing selectors centered below.
fn canvas(
    runtime_summary: Signal<Option<RuntimeSummaryView>>,
    runtime_disabled: impl Fn() -> bool + 'static,
    on_open_runtime: impl Fn() + 'static,
    location_pill: impl IntoElement,
    filing_pill: impl IntoElement,
) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .items_center()
        .justify_center()
        .px(px(theme::SPACING_XL))
        .gap(px(theme::SPACING_MD))
        .child(brand::wordmark_at(theme::font_wordmark()))
        .child(slogan_line(
            runtime_summary,
            runtime_disabled,
            on_open_runtime,
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(theme::SPACING_SM))
                .pt(px(theme::SPACING_SM))
                .child(location_pill)
                .child(filing_pill),
        )
}

fn slogan_parts() -> (&'static str, &'static str, &'static str) {
    copy::language().locale().new_session_slogan()
}

fn slogan_word(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(theme::font_title()))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::foreground)
}

/// The new-session slogan carrying the selected Agent's brand mark.
///
/// Tapping the logo opens the unified Session settings sheet directly so the
/// reader can switch Agent, model, or options right from the hero.
fn slogan_line(
    runtime_summary: Signal<Option<RuntimeSummaryView>>,
    disabled: impl Fn() -> bool + 'static,
    on_open_runtime: impl Fn() + 'static,
) -> impl IntoElement {
    let (lead, connector, trail) = slogan_parts();
    let mark_button = button()
        .test_id("new-session-agent-mark")
        .accessibility_label(copy::text(
            "Open session settings",
            "打开会话设置",
            "開啟工作階段設定",
        ))
        .on_press(on_open_runtime)
        .disabled(disabled)
        .size(px(38.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(theme::RADIUS_CARD))
        .active(|style| style.bg(theme::fill()).opacity(0.75))
        .disabled_style(|style| style.opacity(0.45))
        .child(dynamic(move || {
            let mark = runtime_summary.with(|summary| {
                summary.as_ref().map_or_else(
                    || icon!("sparkles"),
                    |summary| {
                        session::agent_mark_svg(
                            &summary.agent_id,
                            &summary.agent,
                            &summary.model_id,
                        )
                    },
                )
            });
            svg(mark)
                .size(px(28.0))
                .flex_shrink_0()
                .text_color(theme::foreground)
        }));
    let mut row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(theme::SPACING_SM));
    if !lead.is_empty() {
        row = row.child(slogan_word(lead));
    }
    let connector = connector.trim();
    if !connector.is_empty() {
        row = row.child(slogan_word(connector));
    }
    row = row.child(mark_button);
    if !trail.is_empty() {
        row = row.child(slogan_word(trail));
    }
    row
}

/// The mark a chosen row of a sheet wears at its end.
fn chosen_mark(chosen: impl Fn() -> bool + 'static) -> impl IntoElement {
    when(chosen, || {
        svg(icon!("check"))
            .size(px(theme::ICON_MD))
            .flex_shrink_0()
            .text_color(theme::foreground)
    })
}

fn choice_sheet(
    picker: Signal<Option<Picker>>,
    current: Picker,
    title: &'static str,
    content: impl IntoElement,
) -> impl IntoElement {
    chrome::bottom_sheet(
        move || picker.get() == Some(current),
        move || picker.set(None),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.75))
            .min_h(px(0.0))
            .child(chrome::sheet_header(title, move || picker.set(None)))
            .child(
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .child(chrome::sheet_body().child(content)),
            ),
    )
}

/// The rows of one choice: a title, a line of detail, and a mark on the one
/// that is chosen.
fn choice_list<T>(
    items: Signal<Vec<T>>,
    icon: ImageSrc,
    id: impl Fn(&T) -> String + Clone + 'static,
    text_of: impl Fn(&T) -> (String, String) + Clone + 'static,
    chosen: impl Fn(&str) -> bool + Clone + 'static,
    on_select: impl Fn(&str) + Clone + 'static,
) -> impl IntoElement
where
    T: Clone + PartialEq + 'static,
{
    let key_id = id.clone();
    view().flex_col().w_full().child(each(
        move || items.get(),
        move |item| key_id(item),
        move |item, _| {
            let value = {
                let text_of = text_of.clone();
                computed(move || item.with(|item| text_of(item)))
            };
            let key = {
                let id = id.clone();
                computed(move || item.with(|item| id(item)))
            };
            let chosen = chosen.clone();
            let on_select = on_select.clone();
            surface::row_captioned(
                icon.clone(),
                move || SharedString::from(value.get().0),
                move || SharedString::from(value.get().1),
                move || on_select(&key.get_untracked()),
            )
            .border_b_1()
            .border_b_color(theme::hairline)
            .child(chosen_mark(move || chosen(&key.get())))
        },
    ))
}

#[derive(Clone)]
pub struct ProjectBrowserHost {
    pub open: Signal<bool>,
    pub dirs: Signal<Vec<DirectoryEntry>>,
    pub current: Signal<Option<String>>,
    pub parent: Signal<Option<String>>,
    /// The directories the runtime offers as starting points, in its own
    /// order. The sheet lists them so a reader can jump between the places the
    /// host allows instead of climbing to them one folder at a time.
    pub roots: Signal<Vec<String>>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub on_browse: BrowseDirs,
    pub on_open: ProjectOpen,
}

type ProjectOpen = Rc<dyn Fn(&str)>;

/// The directory browser a new project is opened from: where it stands, the
/// way up, the directories below, and the action that opens the one shown.
pub fn project_browser_sheet(host: ProjectBrowserHost) -> impl IntoElement {
    let ProjectBrowserHost {
        open,
        dirs,
        current,
        parent,
        roots,
        busy,
        error,
        on_browse,
        on_open,
    } = host;
    // The path the reader is typing, and whether the field is showing: the
    // sheet opens on the list, and a reader who knows where they are going can
    // type it instead of walking there.
    let typed = signal(String::new());
    let typing = signal(false);
    chrome::bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .w_full()
            .max_h(move || px(window().height.0 * 0.8))
            .min_h(px(0.0))
            .child(chrome::sheet_header(
                copy::text("New project", "新建项目", "新增專案"),
                move || open.set(false),
            ))
            .child(
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_MD))
                    .child(
                        surface::card().child(
                            view()
                                .w_full()
                                .min_h(px(theme::ROW_HEIGHT))
                                .px(px(surface::ROW_INSET))
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_MD))
                                .child(surface::tile(icon!("folder-open")))
                                .child(
                                    // The path is the field: tap it and type a
                                    // directory the list would take too many
                                    // steps to reach.
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(when(move || typing.get(), {
                                            let on_browse = on_browse.clone();
                                            move || {
                                                let on_browse = on_browse.clone();
                                                view()
                                                    .w_full()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(theme::SPACING_SM))
                                                    .child(
                                                        view().flex_1().min_w(px(0.0)).child(
                                                            field::text_field_well(
                                                                typed,
                                                                copy::text(
                                                                    "Type a folder path",
                                                                    "输入文件夹路径",
                                                                    "輸入資料夾路徑",
                                                                ),
                                                            )
                                                            .test_id("project-path"),
                                                        ),
                                                    )
                                                    .child(surface::ghost_button(
                                                        icon!("check"),
                                                        copy::text("Open", "打开", "開啟"),
                                                        move || {
                                                            let path = typed
                                                                .get_untracked()
                                                                .trim()
                                                                .to_owned();
                                                            if !path.is_empty() {
                                                                on_browse(Some(&path));
                                                                typing.set(false);
                                                            }
                                                        },
                                                    ))
                                            }
                                        }))
                                        .child(when(
                                            move || !typing.get(),
                                            move || {
                                                // The path reads as a field
                                                // you can type into, so it is
                                                // one press away from being
                                                // exactly that.
                                                view()
                                                    .w_full()
                                                    .flex_row()
                                                    .items_center()
                                                    .active(|style| style.opacity(0.6))
                                                    .on_press(move || {
                                                        typed.set(
                                                            current
                                                                .get_untracked()
                                                                .unwrap_or_default(),
                                                        );
                                                        typing.set(true);
                                                    })
                                                    .child(
                                                        text(move || {
                                                            current.get().unwrap_or_else(|| {
                                                                copy::text(
                                                                    "Choose a folder",
                                                                    "选择一个文件夹",
                                                                    "選擇一個資料夾",
                                                                )
                                                                .to_owned()
                                                            })
                                                        })
                                                        .w_full()
                                                        .truncate()
                                                        .text_size(px(theme::font_detail()))
                                                        .font_family("monospace")
                                                        .text_color(theme::foreground),
                                                    )
                                            },
                                        )),
                                )
                                .child({
                                    let on_browse = on_browse.clone();
                                    when(
                                        move || parent.with(Option::is_some),
                                        move || {
                                            let on_browse = on_browse.clone();
                                            surface::ghost_button(
                                                icon!("arrow-to-top"),
                                                copy::text(
                                                    "Parent folder",
                                                    "上级文件夹",
                                                    "上層資料夾",
                                                ),
                                                move || {
                                                    if let Some(path) = parent.get_untracked() {
                                                        on_browse(Some(&path));
                                                    }
                                                },
                                            )
                                            .disabled(move || busy.get())
                                        },
                                    )
                                }),
                        ),
                    ),
            )
            .child(
                // The places the runtime offers, as the desktop's picker offers
                // its own: one tap to a root instead of climbing back to it.
                // They are the roots the authority allows, so a reader can see
                // where they are before walking there.
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_SM))
                    .child(when(move || roots.with(Vec::len) > 1, {
                        let on_browse = on_browse.clone();
                        move || {
                            let on_browse = on_browse.clone();
                            surface::card().child(each(
                                move || roots.get(),
                                |root| root.clone(),
                                move |root, _| {
                                    let on_browse = on_browse.clone();
                                    surface::row(
                                        icon!("folder"),
                                        move || {
                                            SharedString::from(root.with(|path| {
                                                path.rsplit('/')
                                                    .next()
                                                    .filter(|name| !name.is_empty())
                                                    .unwrap_or(path.as_str())
                                                    .to_owned()
                                            }))
                                        },
                                        move || {
                                            on_browse(Some(
                                                &root.with_untracked(|path| path.clone()),
                                            ))
                                        },
                                    )
                                    .border_b_1()
                                    .border_b_color(theme::hairline)
                                    .disabled(move || busy.get())
                                    .child(surface::chevron())
                                },
                            ))
                        }
                    })),
            )
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                    view()
                        .w_full()
                        .px(px(theme::SPACING_MD))
                        .child(when(move || !dirs.with(Vec::is_empty), {
                            let on_browse = on_browse.clone();
                            move || {
                                let on_browse = on_browse.clone();
                                surface::card().child(each(
                                    move || dirs.get(),
                                    |directory| directory.path.clone(),
                                    move |directory, _| {
                                        let on_browse = on_browse.clone();
                                        surface::row(
                                            icon!("folder"),
                                            move || {
                                                SharedString::from(
                                                    directory.with(|entry| entry.name.clone()),
                                                )
                                            },
                                            move || {
                                                on_browse(Some(
                                                    &directory
                                                        .with_untracked(|entry| entry.path.clone()),
                                                ))
                                            },
                                        )
                                        .border_b_1()
                                        .border_b_color(theme::hairline)
                                        .disabled(move || busy.get())
                                        .child(surface::chevron())
                                    },
                                ))
                            }
                        }))
                        .child(when(
                            move || busy.get(),
                            || {
                                text(copy::text("Loading…", "正在加载…", "正在載入…"))
                                    .p(px(theme::SPACING_SM))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted)
                            },
                        ))
                        .child(when(
                            move || error.with(Option::is_some),
                            move || {
                                text(move || error.get().unwrap_or_default())
                                    .p(px(theme::SPACING_SM))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::accent_red)
                            },
                        )),
                ),
            )
            .child(
                chrome::sheet_body().pt(px(theme::SPACING_MD)).child(
                    action::solid(
                        copy::text("Open project", "打开项目", "開啟專案"),
                        move || {
                            if let Some(path) = current.get_untracked() {
                                on_open(&path);
                            }
                        },
                    )
                    .w_full()
                    .disabled(move || busy.get() || current.with(Option::is_none)),
                ),
            ),
    )
}
