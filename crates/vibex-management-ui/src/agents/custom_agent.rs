//! Custom ACP Agent creation form rendered inside a centered reading-width
//! workbench stage.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, multiline_field, secondary_btn, section_card, text_field,
};

use crate::{
    agents::AgentsLocalState,
    bridge::{CustomAgentSubmit, ManagementBridge, ManagementCommand},
};

/// Render the Custom ACP Agent creation form card.
pub fn render_custom_agent_editor(
    local: AgentsLocalState,
    busy: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_cancel = bridge.clone();
    let b_submit = bridge;

    let id_sig = local.custom_id;
    let label_sig = local.custom_label;
    let desc_sig = local.custom_description;
    let cmd_sig = local.custom_command;
    let args_sig = local.custom_args;
    let env_sig = local.custom_env;

    let id_field = form_field_block(
        locale.tr("Agent ID", "Agent ID", "Agent ID"),
        Some(locale.tr(
            "Lowercase kebab-case identifier, e.g. my-acp-agent",
            "小写短横线标识，例如 my-acp-agent",
            "小寫連字號識別碼，例如 my-acp-agent",
        )),
        text_field(
            id_sig.get(),
            "my-acp-agent",
            true,
            false,
            true,
            None,
            theme,
            move |v| id_sig.set(v),
        ),
        theme,
    );

    let label_field = form_field_block(
        locale.tr("Display name", "显示名称", "顯示名稱"),
        None,
        text_field(
            label_sig.get(),
            locale.tr("My ACP Agent", "我的 ACP Agent", "我的 ACP Agent"),
            false,
            false,
            true,
            None,
            theme,
            move |v| label_sig.set(v),
        ),
        theme,
    );

    let desc_field = form_field_block(
        locale.tr("Description", "描述", "描述"),
        Some(locale.tr("Optional", "可选", "選填")),
        text_field(
            desc_sig.get(),
            locale.tr(
                "Short summary shown in Agent lists",
                "显示在 Agent 列表中的简短说明",
                "顯示在 Agent 清單中的簡短說明",
            ),
            false,
            false,
            true,
            None,
            theme,
            move |v| desc_sig.set(v),
        ),
        theme,
    );

    let cmd_field = form_field_block(
        locale.tr("ACP command", "ACP 命令", "ACP 指令"),
        Some(locale.tr(
            "Executable path or command name on PATH",
            "可执行文件路径或 PATH 中的命令名",
            "可執行檔路徑或 PATH 中的指令名稱",
        )),
        text_field(
            cmd_sig.get(),
            "npx",
            true,
            false,
            true,
            None,
            theme,
            move |v| cmd_sig.set(v),
        ),
        theme,
    );

    let args_field = form_field_block(
        locale.tr("Arguments", "命令参数", "指令參數"),
        Some(locale.tr(
            "Space-separated command arguments (optional)",
            "空格分隔的启动参数（可选）",
            "以空白分隔的啟動參數（選填）",
        )),
        text_field(
            args_sig.get(),
            "-y @org/my-acp-agent",
            true,
            false,
            true,
            None,
            theme,
            move |v| args_sig.set(v),
        ),
        theme,
    );

    let env_field = form_field_block(
        locale.tr("Environment variables", "环境变量", "環境變數"),
        Some(locale.tr(
            "One KEY=value pair per line (optional)",
            "每行一个 KEY=value 键值对（可选）",
            "每行一個 KEY=value 鍵值對（選填）",
        )),
        multiline_field(
            env_sig.get(),
            "API_BASE_URL=https://example.com\nLOG_LEVEL=info",
            true,
            96.0,
            true,
            theme,
            move |v| env_sig.set(v),
        ),
        theme,
    );

    let footer = view()
        .w_full()
        .pt(px(12.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(secondary_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            busy,
            true,
            32.0,
            theme,
            move || {
                b_cancel.send(ManagementCommand::CloseCustomAgentEditor);
            },
        ))
        .child(accent_cta_btn(
            locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
            None,
            busy,
            32.0,
            theme,
            move || {
                b_submit.send(ManagementCommand::CreateCustomAgent(CustomAgentSubmit {
                    id: id_sig.get_untracked(),
                    label: label_sig.get_untracked(),
                    description: desc_sig.get_untracked(),
                    command: cmd_sig.get_untracked(),
                    args: args_sig.get_untracked(),
                    env_text: env_sig.get_untracked(),
                }));
            },
        ))
        .into_element();

    let card = section_card(
        Some(locale.tr("Add custom ACP Agent", "添加自定义 ACP Agent", "新增自訂 ACP Agent")),
        Some(locale.tr(
            "Register a local Agent Client Protocol (ACP) executable so Vibex can launch and manage sessions with it.",
            "注册一个本地 ACP 协议可执行程序，供 Vibex 启动并管理会话。",
            "註冊一個本機 ACP 協定可執行程式，供 Vibex 啟動並管理工作階段。",
        )),
        None,
        vec![
            view()
                .w_full()
                .p(px(12.0))
                .flex_col()
                .gap(px(14.0))
                .child(id_field)
                .child(label_field)
                .child(desc_field)
                .child(cmd_field)
                .child(args_field)
                .child(env_field)
                .child(footer)
                .into_element(),
        ],
        theme,
    );

    card.into_element()
}

fn form_field_block(label: &str, hint: Option<&str>, control: AnyElement, theme: NshTheme) -> View {
    let mut header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(label.to_string())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
    if let Some(hint_text) = hint {
        header = header.child(
            text(hint_text.to_string())
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
        );
    }

    view()
        .w_full()
        .flex_col()
        .gap(px(6.0))
        .child(header)
        .child(control)
}
