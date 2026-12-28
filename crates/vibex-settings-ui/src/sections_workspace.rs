//! Session, Archived, Helper AI, Bot, and Repo Hub settings pages for the NSH
//! Settings surface. Strictly borderless tonal color-block design.

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::IntelligentUiMode;
use vibex_desktop_model::{
    ComposerQueueSendMode, HelperAiSource, MessageSendKey, ReasoningDisplayMode,
    ReasoningExpansionMode, RepoHubDefaultTab, SessionContentWidthMode,
};

use crate::{
    bridge::{
        ArchivedFolderItem, ArchivedGroupItem, ArchivedSelectionKey, ArchivedSessionItem,
        ArchivedSortOrder, ArchivedTypeFilter, HelperAiTestSnapshot, SettingsBridge,
        SettingsCommand, SettingsLocale, SettingsSection, SettingsSnapshot,
    },
    controls::{
        DropdownOption, SegmentItem, callout_banner, card_block, danger_btn, ghost_btn, icon_btn,
        muted_pill, number_stepper, primary_btn, secondary_btn, segmented_control, select_dropdown,
        setting_row, settings_card, status_badge, text_field, toggle_switch,
    },
    icons,
    state::{ActiveSettingsModal, SettingsUiSignals},
    theme::{SettingsTheme, mix_hsla, with_alpha},
};

fn is_highlighted(signals: SettingsUiSignals, title: &str) -> bool {
    signals
        .highlighted_title
        .get()
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case(title))
}

// ---------------------------------------------------------------------------
// 5. Session
// ---------------------------------------------------------------------------

pub fn render_session_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let sess = &snap.session;
    let behavior = &snap.desktop_behavior;

    // -- Layout & Cards --
    let turn_rail = sess.turn_preview_rail;
    let b_rail = bridge.clone();
    let rail_title = locale.tr("Turn preview rail", "轮次预览导轨", "輪次預覽導軌");
    let rail_row = setting_row(
        rail_title,
        Some(
            locale
                .tr(
                    "Show a quick-jump navigation rail alongside session turns.",
                    "在会话侧边显示轮次快速跳转导轨。",
                    "在工作階段側邊顯示輪次快速跳轉導軌。",
                )
                .to_string(),
        ),
        toggle_switch(turn_rail, false, theme, move || {
            b_rail.send(SettingsCommand::SetTurnPreviewRail(!turn_rail));
        }),
        stacked,
        is_highlighted(signals, rail_title),
        theme,
    );

    let gen_status = sess.show_agent_generation_status;
    let b_gen = bridge.clone();
    let gen_row = setting_row(
        locale.tr(
            "Show agent generation status",
            "显示 Agent 生成状态",
            "顯示 Agent 生成狀態",
        ),
        Some(
            locale
                .tr(
                    "Display live streaming status chips while the Agent is responding.",
                    "Agent 输出过程中在气泡底部显示实时生成状态。",
                    "Agent 輸出過程中於氣泡底部顯示即時生成狀態。",
                )
                .to_string(),
        ),
        toggle_switch(gen_status, false, theme, move || {
            b_gen.send(SettingsCommand::SetShowAgentGenerationStatus(!gen_status));
        }),
        stacked,
        false,
        theme,
    );

    let width_idx = match sess.content_width {
        SessionContentWidthMode::Narrow => 0,
        SessionContentWidthMode::Standard => 1,
        SessionContentWidthMode::Full => 2,
    };
    let b_width = bridge.clone();
    let width_title = locale.tr("Session content width", "会话内容宽度", "工作階段內容寬度");
    let width_row = setting_row(
        width_title,
        Some(
            locale
                .tr(
                    "Maximum reading width of the conversation column.",
                    "对话内容区域的最大阅读宽度。",
                    "對話內容區域的最大閱讀寬度。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Narrow", "窄幅", "窄幅")),
                SegmentItem::text(locale.tr("Standard", "标准", "標準")),
                SegmentItem::text(locale.tr("Full", "全宽", "全寬")),
            ],
            width_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = match idx {
                    0 => SessionContentWidthMode::Narrow,
                    2 => SessionContentWidthMode::Full,
                    _ => SessionContentWidthMode::Standard,
                };
                b_width.send(SettingsCommand::SetSessionContentWidth(mode));
            },
        ),
        stacked,
        is_highlighted(signals, width_title),
        theme,
    );

    let reason_idx = match sess.reasoning_display_mode {
        ReasoningDisplayMode::LatestAtBottom => 0,
        ReasoningDisplayMode::Timeline => 1,
    };
    let b_reason = bridge.clone();
    let reason_title = locale.tr("Reasoning display", "思考过程显示", "思考過程顯示");
    let reason_row = setting_row(
        reason_title,
        Some(
            locale
                .tr(
                    "Keep reasoning pinned at the bottom or inline inside the turn timeline.",
                    "将思考块固定在底部最新处，或按时间线内联展示。",
                    "將思考區塊固定於底部最新處，或依時間軸內嵌顯示。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Latest at bottom", "固定在底部", "固定於底部")),
                SegmentItem::text(locale.tr("Timeline", "时间线内联", "時間軸內嵌")),
            ],
            reason_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    ReasoningDisplayMode::LatestAtBottom
                } else {
                    ReasoningDisplayMode::Timeline
                };
                b_reason.send(SettingsCommand::SetReasoningDisplayMode(mode));
            },
        ),
        stacked,
        is_highlighted(signals, reason_title),
        theme,
    );

    let reason_exp = sess.reasoning_expanded_by_default;
    let b_rexp = bridge.clone();
    let rexp_row = setting_row(
        locale.tr(
            "Reasoning expanded by default",
            "默认展开思考过程",
            "預設展開思考過程",
        ),
        None,
        toggle_switch(reason_exp, false, theme, move || {
            b_rexp.send(SettingsCommand::SetReasoningExpandedByDefault(!reason_exp));
        }),
        stacked,
        false,
        theme,
    );

    let rexp_mode_idx = match sess.reasoning_expansion_mode {
        ReasoningExpansionMode::Full => 0,
        ReasoningExpansionMode::Window => 1,
    };
    let b_rexp_mode = bridge.clone();
    let rexp_mode_row = setting_row(
        locale.tr(
            "Reasoning expansion mode",
            "思考展开显示方式",
            "思考展開顯示方式",
        ),
        Some(
            locale
                .tr(
                    "Stream the full thought block or a compact rolling window.",
                    "展开时显示完整思考文本或滚动显示最新几行。",
                    "展開時顯示完整思考文字或捲動顯示最新數行。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Full", "完整内容", "完整內容")),
                SegmentItem::text(locale.tr("Window", "滚动窗口", "捲動視窗")),
            ],
            rexp_mode_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    ReasoningExpansionMode::Full
                } else {
                    ReasoningExpansionMode::Window
                };
                b_rexp_mode.send(SettingsCommand::SetReasoningExpansionMode(mode));
            },
        ),
        stacked,
        false,
        theme,
    );

    let enh_cmd = sess.enhanced_command_execution_display;
    let b_ecmd = bridge.clone();
    let ecmd_row = setting_row(
        locale.tr(
            "Enhanced command execution display",
            "增强命令执行展示",
            "增強指令執行顯示",
        ),
        Some(
            locale
                .tr(
                    "Render structured command cards with exit badges and output previews.",
                    "以结构化卡片展示命令、退出码与输出预览。",
                    "以結構化卡片顯示指令、結束碼與輸出預覽。",
                )
                .to_string(),
        ),
        toggle_switch(enh_cmd, false, theme, move || {
            b_ecmd.send(SettingsCommand::SetEnhancedCommandExecutionDisplay(
                !enh_cmd,
            ));
        }),
        stacked,
        false,
        theme,
    );

    let enh_file = sess.enhanced_file_operation_display;
    let b_efile = bridge.clone();
    let efile_row = setting_row(
        locale.tr(
            "Enhanced file operation display",
            "增强文件操作展示",
            "增強檔案操作顯示",
        ),
        Some(
            locale
                .tr(
                    "Show inline diff summaries for file reads, edits, and writes.",
                    "在时间线中以结构化 Diff 卡片展示文件读写与编辑。",
                    "於時間軸中以結構化 Diff 卡片顯示檔案讀寫與編輯。",
                )
                .to_string(),
        ),
        toggle_switch(enh_file, false, theme, move || {
            b_efile.send(SettingsCommand::SetEnhancedFileOperationDisplay(!enh_file));
        }),
        stacked,
        false,
        theme,
    );

    let collapse_tools = sess.auto_collapse_tool_calls;
    let b_ctools = bridge.clone();
    let ctools_title = locale.tr(
        "Auto-collapse tool calls",
        "自动折叠工具调用",
        "自動摺疊工具呼叫",
    );
    let ctools_row = setting_row(
        ctools_title,
        Some(
            locale
                .tr(
                    "Fold runs of tool calls into a compact one-line summary.",
                    "将连续工具调用折叠为紧凑单行摘要。",
                    "將連續工具呼叫摺疊為精簡單行摘要。",
                )
                .to_string(),
        ),
        toggle_switch(collapse_tools, false, theme, move || {
            b_ctools.send(SettingsCommand::SetAutoCollapseToolCalls(!collapse_tools));
        }),
        stacked,
        is_highlighted(signals, ctools_title),
        theme,
    );

    let display_card = settings_card(
        Some(locale.tr("Display & cards", "布局与卡片展示", "版面與卡片顯示")),
        None,
        None,
        vec![
            rail_row,
            gen_row,
            width_row,
            reason_row,
            rexp_row,
            rexp_mode_row,
            ecmd_row,
            efile_row,
            ctools_row,
        ],
        theme,
    );

    // -- Session extensions (exact order: Message reactions, Auto-update title, Predict next input, Intelligent UI) --
    let reactions = snap.message_reactions_enabled;
    let b_react = bridge.clone();
    let react_row = setting_row(
        locale.tr("Message reactions", "消息表情回应", "訊息表情回應"),
        Some(
            locale
                .tr(
                    "Allow Agents to acknowledge messages with a quick emoji reaction.",
                    "允许 Agent 用轻量的表情回应确认你的消息。",
                    "允許 Agent 以輕量表情回應確認你的訊息。",
                )
                .to_string(),
        ),
        toggle_switch(reactions, false, theme, move || {
            b_react.send(SettingsCommand::SetMessageReactionsEnabled(!reactions));
        }),
        stacked,
        is_highlighted(
            signals,
            locale.tr("Session extensions", "会话扩展能力", "工作階段擴充功能"),
        ),
        theme,
    );

    let auto_title = sess.auto_update_session_title;
    let b_atitle = bridge.clone();
    let atitle_row = setting_row(
        locale.tr(
            "Auto-update session title",
            "自动更新会话标题",
            "自動更新工作階段標題",
        ),
        Some(
            locale
                .tr(
                    "Keep the session title aligned as the conversation topic shifts.",
                    "随对话主题变化自动刷新当前会话标题。",
                    "隨對話主題變化自動更新目前工作階段標題。",
                )
                .to_string(),
        ),
        toggle_switch(auto_title, false, theme, move || {
            b_atitle.send(SettingsCommand::SetAutoUpdateSessionTitle(!auto_title));
        }),
        stacked,
        false,
        theme,
    );

    let predict = sess.predict_session_input;
    let b_pred = bridge.clone();
    let pred_row = setting_row(
        locale.tr("Predict next input", "预测下一条输入", "預測下一則輸入"),
        Some(
            locale
                .tr(
                    "Suggest a Tab-acceptable follow-up prompt in the composer after a turn.",
                    "每轮完成后在输入框提供可按 Tab 采纳的后续建议。",
                    "每輪完成後於輸入框提供可按 Tab 採納的後續建議。",
                )
                .to_string(),
        ),
        toggle_switch(predict, false, theme, move || {
            b_pred.send(SettingsCommand::SetPredictSessionInput(!predict));
        }),
        stacked,
        false,
        theme,
    );

    let iui_idx = match sess.intelligent_ui_mode {
        IntelligentUiMode::Off => 0,
        IntelligentUiMode::NativeOnly => 1,
        IntelligentUiMode::Full => 2,
    };
    let b_iui = bridge.clone();
    let iui_row = setting_row(
        locale.tr("Intelligent UI", "智能 UI 卡片", "智慧 UI 卡片"),
        Some(
            locale
                .tr(
                    "Allow Agents to render interactive cards or rich HTML previews in the timeline.",
                    "控制 Agent 是否可在时间线中渲染交互式卡片或完整 HTML 界面。",
                    "控制 Agent 是否可於時間軸中渲染互動卡片或完整 HTML 介面。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Off", "关闭", "關閉")),
                SegmentItem::text(locale.tr("Native only", "仅原生组件", "僅原生元件")),
                SegmentItem::text(locale.tr("Full", "完整支持", "完整支援")),
            ],
            iui_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = match idx {
                    1 => IntelligentUiMode::NativeOnly,
                    2 => IntelligentUiMode::Full,
                    _ => IntelligentUiMode::Off,
                };
                b_iui.send(SettingsCommand::SetIntelligentUiMode(mode));
            },
        ),
        stacked,
        false,
        theme,
    );

    let inline_code_hl = sess.inline_code_highlight_enabled;
    let b_inline_code = bridge.clone();
    let inline_code_row = setting_row(
        locale.tr(
            "Inline code highlighting",
            "行内代码彩色高亮",
            "行內程式碼彩色高亮",
        ),
        Some(
            locale
                .tr(
                    "Tint inline code spans in session replies so identifiers, keys, and commands stand out clearly.",
                    "为会话回复中的行内代码片段添加柔和的彩色高亮涂层，让字段名、状态值与命令更易辨识。",
                    "為工作階段回覆中的行內程式碼片段加入柔和的彩色高亮塗層，讓欄位名、狀態值與指令更易辨識。",
                )
                .to_string(),
        ),
        toggle_switch(inline_code_hl, false, theme, move || {
            b_inline_code.send(SettingsCommand::SetInlineCodeHighlightEnabled(
                !inline_code_hl,
            ));
        }),
        stacked,
        false,
        theme,
    );

    let file_hover = sess.file_hover_preview_enabled;
    let b_file_hover = bridge.clone();
    let file_hover_row = setting_row(
        locale.tr(
            "File reference hover preview",
            "文件引用悬停预览",
            "檔案引用懸停預覽",
        ),
        Some(
            locale
                .tr(
                    "Show an interactive code, folder, or image preview popover when hovering over file links in replies.",
                    "鼠标悬停在会话回复中的文件引用上时，弹出支持滚动、语法高亮和行号定位的预览面板。",
                    "滑鼠懸停在工作階段回覆中的檔案引用上時，彈出支援捲動、語法高亮與行號定位的預覽面板。",
                )
                .to_string(),
        ),
        toggle_switch(file_hover, false, theme, move || {
            b_file_hover.send(SettingsCommand::SetFileHoverPreviewEnabled(!file_hover));
        }),
        stacked,
        false,
        theme,
    );

    let ext_card = settings_card(
        Some(locale.tr("Session extensions", "会话扩展能力", "工作階段擴充功能")),
        None,
        None,
        vec![
            react_row,
            atitle_row,
            pred_row,
            iui_row,
            inline_code_row,
            file_hover_row,
        ],
        theme,
    );

    // -- Composer & Auto-continue --
    let queue_idx = match snap.composer_queue_mode {
        ComposerQueueSendMode::Automatic => 0,
        ComposerQueueSendMode::Manual => 1,
    };
    let b_queue = bridge.clone();
    let queue_row = setting_row(
        locale.tr("Queue sending", "队列消息发送", "佇列訊息傳送"),
        Some(
            locale
                .tr(
                    "Automatically dispatch queued follow-ups when a turn completes, or hold for manual send.",
                    "当前轮次完成后自动发送排队消息，或等待手动触发。",
                    "目前輪次完成後自動傳送排隊訊息，或等待手動觸發。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Automatic", "自动发送", "自動傳送")),
                SegmentItem::text(locale.tr("Manual", "手动确认", "手動確認")),
            ],
            queue_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let mode = if idx == 0 {
                    ComposerQueueSendMode::Automatic
                } else {
                    ComposerQueueSendMode::Manual
                };
                b_queue.send(SettingsCommand::SetComposerQueueMode(mode));
            },
        ),
        stacked,
        false,
        theme,
    );

    let send_idx = match snap.composer_send_key {
        MessageSendKey::Enter => 0,
        MessageSendKey::CommandEnter => 1,
    };
    let b_send = bridge.clone();
    let send_title = locale.tr("Composer send key", "消息发送快捷键", "訊息傳送快捷鍵");
    let send_row = setting_row(
        send_title,
        Some(
            locale
                .tr(
                    "Choose whether Enter sends immediately or inserts a newline.",
                    "选择按 Enter 直接发送还是换行。",
                    "選擇按 Enter 直接傳送或是換行。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text("Enter"),
                SegmentItem::text("Cmd / Ctrl + Enter"),
            ],
            send_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let key = if idx == 0 {
                    MessageSendKey::Enter
                } else {
                    MessageSendKey::CommandEnter
                };
                b_send.send(SettingsCommand::SetComposerSendKey(key));
            },
        ),
        stacked,
        is_highlighted(signals, send_title),
        theme,
    );

    let ac_default = sess.auto_continue_enabled_by_default;
    let b_ac = bridge.clone();
    let ac_title = locale.tr("Auto-continue", "自动继续", "自動繼續");
    let ac_row = setting_row(
        ac_title,
        Some(
            locale
                .tr(
                    "Enable automatic continuation by default for all projects.",
                    "为所有项目默认开启自动继续执行。",
                    "為所有專案預設開啟自動繼續執行。",
                )
                .to_string(),
        ),
        toggle_switch(ac_default, false, theme, move || {
            b_ac.send(SettingsCommand::SetAutoContinueEnabledByDefault(
                !ac_default,
            ));
        }),
        stacked,
        is_highlighted(signals, ac_title),
        theme,
    );

    let ac_ov = snap.auto_continue_override_count;
    let b_ac_clear = bridge.clone();
    let ac_clear_row = setting_row(
        locale.tr(
            "Per-project & session overrides",
            "项目与会话级覆盖",
            "專案與工作階段層級覆蓋",
        ),
        Some(locale.tr_fmt(
            "{count} project/session override(s) saved.",
            "当前已保存 {count} 项独立覆盖配置。",
            "目前已儲存 {count} 項獨立覆蓋設定。",
            &[("count", ac_ov.to_string())],
        )),
        secondary_btn(
            locale.tr("Clear defaults", "清除覆盖", "清除覆蓋"),
            None,
            !ac_default && ac_ov == 0,
            true,
            30.0,
            theme,
            move || b_ac_clear.send(SettingsCommand::ClearAutoContinueOverrides),
        ),
        stacked,
        false,
        theme,
    );

    let composer_card = settings_card(
        Some(locale.tr(
            "Composer & continuation",
            "输入与自动继续",
            "輸入與自動繼續",
        )),
        None,
        None,
        vec![queue_row, send_row, ac_row, ac_clear_row],
        theme,
    );

    // -- Agent notifications --
    let master_on = behavior.notifications_enabled;
    let n_comp = behavior.notify_agent_completed;
    let n_input = behavior.notify_agent_needs_input;
    let n_fail = behavior.notify_agent_failed;
    let b_nc = bridge.clone();
    let b_ni = bridge.clone();
    let b_nf = bridge.clone();
    let notif_title = locale.tr("Agent notifications", "Agent 事件通知", "Agent 事件通知");
    let mut notif_rows = Vec::new();
    if !master_on {
        notif_rows.push(card_block(
            callout_banner(
                icons::info(),
                locale.tr(
                    "System notifications are turned off in General.",
                    "系统通知总开关已在“通用”中关闭。",
                    "系統通知總開關已在「一般」中關閉。",
                ),
                theme.fg_muted,
                None,
                theme,
            ),
            false,
            theme,
        ));
    }
    notif_rows.push(setting_row(
        locale.tr("Completed", "工作完成", "工作完成"),
        Some(
            locale
                .tr(
                    "Notify when an Agent finishes a response.",
                    "Agent 完成回复时发送通知。",
                    "Agent 完成回覆時傳送通知。",
                )
                .to_string(),
        ),
        toggle_switch(n_comp, !master_on, theme, move || {
            b_nc.send(SettingsCommand::SetNotifyAgentCompleted(!n_comp));
        }),
        stacked,
        is_highlighted(signals, notif_title),
        theme,
    ));
    notif_rows.push(setting_row(
        locale.tr("Needs input", "需要确认", "需要確認"),
        Some(
            locale
                .tr(
                    "Notify when an Agent asks for approval or input.",
                    "Agent 请求权限审批或等待输入时发送通知。",
                    "Agent 請求權限審批或等待輸入時傳送通知。",
                )
                .to_string(),
        ),
        toggle_switch(n_input, !master_on, theme, move || {
            b_ni.send(SettingsCommand::SetNotifyAgentNeedsInput(!n_input));
        }),
        stacked,
        false,
        theme,
    ));
    notif_rows.push(setting_row(
        locale.tr("Failed", "出现错误", "發生錯誤"),
        Some(
            locale
                .tr(
                    "Notify when an Agent turn stops with an error.",
                    "Agent 执行出错中断时发送通知。",
                    "Agent 執行出錯中斷時傳送通知。",
                )
                .to_string(),
        ),
        toggle_switch(n_fail, !master_on, theme, move || {
            b_nf.send(SettingsCommand::SetNotifyAgentFailed(!n_fail));
        }),
        stacked,
        false,
        theme,
    ));

    let notif_card = settings_card(Some(notif_title), None, None, notif_rows, theme);

    // -- Runtime, agents & archived shortcut --
    let b_clear_rt = bridge.clone();
    let b_open_mgmt = bridge.clone();
    let b_go_arch = bridge.clone();
    let rt_card = settings_card(
        Some(locale.tr("Runtime & archive", "运行时与归档", "執行階段與封存")),
        None,
        None,
        vec![
            setting_row(
                locale.tr("Remembered runtime", "记住的运行时", "記住的執行階段"),
                Some(
                    locale
                        .tr(
                            "Clear the last connected remote runtime so Vibex starts on Local.",
                            "清除上次记住的远端运行时，下次启动回到本地。",
                            "清除上次記住的遠端執行階段，下次啟動回到本機。",
                        )
                        .to_string(),
                ),
                secondary_btn(
                    locale.tr("Clear", "清除", "清除"),
                    None,
                    !snap.has_remembered_runtime,
                    true,
                    30.0,
                    theme,
                    move || b_clear_rt.send(SettingsCommand::ClearRememberedRuntime),
                ),
                stacked,
                false,
                theme,
            ),
            setting_row(
                locale.tr("Agent management", "Agent 与模型管理", "Agent 與模型管理"),
                Some(
                    locale
                        .tr(
                            "Configure installed Agents, providers, and model gateway routes.",
                            "配置已安装的 Agent、模型供应商与路由网关。",
                            "設定已安裝的 Agent、模型供應商與路由閘道。",
                        )
                        .to_string(),
                ),
                secondary_btn(
                    locale.tr("Open Management", "打开管理中心", "開啟管理中心"),
                    Some(icons::external_link()),
                    false,
                    true,
                    30.0,
                    theme,
                    move || b_open_mgmt.send(SettingsCommand::OpenAgentManagement),
                ),
                stacked,
                false,
                theme,
            ),
            setting_row(
                locale.tr("Archived sessions", "已归档会话", "已封存工作階段"),
                Some(
                    locale
                        .tr(
                            "Browse, restore, or permanently remove archived sessions and folders.",
                            "浏览、恢复或永久删除已归档的会话与文件夹。",
                            "瀏覽、還原或永久刪除已封存的工作階段與資料夾。",
                        )
                        .to_string(),
                ),
                secondary_btn(
                    locale.tr("Manage", "前往管理", "前往管理"),
                    Some(icons::archive()),
                    false,
                    true,
                    30.0,
                    theme,
                    move || {
                        b_go_arch.send(SettingsCommand::SelectSection(SettingsSection::Archived))
                    },
                ),
                stacked,
                false,
                theme,
            ),
        ],
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(display_card)
        .child(ext_card)
        .child(composer_card)
        .child(notif_card)
        .child(rt_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 6. Archived
// ---------------------------------------------------------------------------

fn archived_sort_timestamp(
    sort_order: ArchivedSortOrder,
    archived_at_ms: i64,
    active_at_ms: i64,
    created_at_ms: i64,
) -> i64 {
    match sort_order {
        ArchivedSortOrder::ArchivedAt => archived_at_ms,
        ArchivedSortOrder::LastActiveAt => active_at_ms,
        ArchivedSortOrder::CreatedAt => created_at_ms,
    }
}

fn text_matches_query(q: &str, value: &str) -> bool {
    !value.is_empty() && value.to_lowercase().contains(q)
}

fn session_matches_archived_query(q: &str, item: &ArchivedSessionItem) -> bool {
    if q.is_empty() {
        return true;
    }
    text_matches_query(q, &item.title)
        || text_matches_query(q, &item.workspace_root)
        || text_matches_query(q, &item.project_name)
        || text_matches_query(q, &item.agent_id)
        || text_matches_query(q, &item.agent_label)
}

fn group_self_matches_archived_query(q: &str, group: &ArchivedGroupItem) -> bool {
    if q.is_empty() {
        return true;
    }
    text_matches_query(q, &group.name) || text_matches_query(q, &group.project_name)
}

fn group_matches_archived_query(q: &str, group: &ArchivedGroupItem) -> bool {
    group_self_matches_archived_query(q, group)
        || group
            .sessions
            .iter()
            .any(|s| session_matches_archived_query(q, s))
}

fn folder_self_matches_archived_query(q: &str, folder: &ArchivedFolderItem) -> bool {
    if q.is_empty() {
        return true;
    }
    text_matches_query(q, &folder.name) || text_matches_query(q, &folder.project_name)
}

fn folder_matches_archived_query(q: &str, folder: &ArchivedFolderItem) -> bool {
    folder_self_matches_archived_query(q, folder)
        || folder
            .folders
            .iter()
            .any(|f| folder_matches_archived_query(q, f))
        || folder
            .groups
            .iter()
            .any(|g| group_matches_archived_query(q, g))
        || folder
            .sessions
            .iter()
            .any(|s| session_matches_archived_query(q, s))
}

fn group_has_pending_restore(group: &ArchivedGroupItem, pending: &BTreeSet<String>) -> bool {
    group.sessions.iter().any(|s| pending.contains(&s.id))
}

fn folder_has_pending_restore(folder: &ArchivedFolderItem, pending: &BTreeSet<String>) -> bool {
    folder.sessions.iter().any(|s| pending.contains(&s.id))
        || folder
            .groups
            .iter()
            .any(|g| group_has_pending_restore(g, pending))
        || folder
            .folders
            .iter()
            .any(|f| folder_has_pending_restore(f, pending))
}

fn folder_session_count(folder: &ArchivedFolderItem) -> usize {
    folder.sessions.len()
        + folder
            .groups
            .iter()
            .map(|g| g.sessions.len())
            .sum::<usize>()
        + folder
            .folders
            .iter()
            .map(folder_session_count)
            .sum::<usize>()
}

fn render_archived_checkbox(
    selected: bool,
    row_bg: Hsla,
    theme: SettingsTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
    // Derive the unchecked box directly from the hosting row background so
    // checkboxes stay clearly visible on both white/tile session rows and
    // subtle-tinted folder/group rows across all light and dark themes.
    let unchecked_bg = mix_hsla(row_bg, theme.fg, if theme.dark { 0.22 } else { 0.20 });
    let unchecked_hover = mix_hsla(row_bg, theme.fg, if theme.dark { 0.30 } else { 0.28 });
    let checked_hover = mix_hsla(
        theme.primary,
        theme.fg,
        if theme.dark { 0.10 } else { 0.08 },
    );
    button()
        .on_press(on_toggle)
        .size(px(18.0))
        .rounded(px(5.0))
        .flex_shrink_0()
        .cursor_pointer()
        .bg(if selected {
            theme.primary
        } else {
            unchecked_bg
        })
        .hover(move |s| {
            s.bg(if selected {
                checked_hover
            } else {
                unchecked_hover
            })
        })
        .transition_all()
        .duration(120.0)
        .ease_out()
        .active(|s| s.scale(0.92))
        .flex_row()
        .items_center()
        .justify_center()
        .children(selected.then(|| {
            svg(icons::check())
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(theme.primary_fg)
        }))
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_archived_session_row(
    item: &ArchivedSessionItem,
    indent: f32,
    pending_restore_ids: &BTreeSet<String>,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let key = ArchivedSelectionKey::Session(item.id.clone());
    let selected = signals.archived_selected.get().contains(&key);
    let restoring = pending_restore_ids.contains(&item.id);
    let key_toggle = key.clone();
    let id_preview = item.id.clone();
    let id_restore_open = item.id.clone();
    let id_restore = item.id.clone();
    let id_del = item.id.clone();
    let display_title = if item.title.trim().is_empty() {
        locale
            .tr("Untitled session", "未命名会话", "未命名工作階段")
            .to_string()
    } else {
        item.title.clone()
    };
    let title_del = display_title.clone();

    let b_preview = bridge.clone();
    let b_ro = bridge.clone();
    let b_r = bridge;

    let row_bg = if selected {
        theme.tinted_surface(theme.primary)
    } else {
        theme.nested_tile_bg()
    };
    let hover_bg = mix_hsla(row_bg, theme.fg, if theme.dark { 0.055 } else { 0.035 });
    let logo_badge_bg = if selected {
        with_alpha(theme.surface_card, if theme.dark { 0.72 } else { 0.92 })
    } else {
        theme.surface_card
    };

    let brand_id = if item.agent_brand_identity.is_empty() {
        item.agent_id.as_str()
    } else {
        item.agent_brand_identity.as_str()
    };

    let agent_meta = if item.is_terminal {
        format!(
            "{} · {}",
            item.agent_label,
            locale.tr("Terminal", "终端", "終端機")
        )
    } else {
        item.agent_label.clone()
    };
    let meta_line = format!(
        "{} · {} · {} {} · {} {}",
        item.project_name,
        agent_meta,
        locale.tr("Archived", "归档于", "封存於"),
        item.archived_at_label,
        locale.tr("Active", "活跃于", "活躍於"),
        item.active_at_label,
    );

    view()
        .w_full()
        .pl(px(indent))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(12.0))
                .rounded(px(10.0))
                .bg(row_bg)
                .transition_colors()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(render_archived_checkbox(
                            selected,
                            row_bg,
                            theme,
                            move || {
                                let mut set = signals.archived_selected.get_untracked();
                                if !set.remove(&key_toggle) {
                                    set.insert(key_toggle.clone());
                                }
                                signals.archived_selected.set(set);
                            },
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    b_preview.send(SettingsCommand::OpenArchivedSessionPreview(
                                        id_preview.clone(),
                                    ));
                                })
                                .flex_row()
                                .items_center()
                                .justify_start()
                                .gap(px(10.0))
                                .py(px(9.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .cursor_pointer()
                                .child(
                                    view()
                                        .size(px(28.0))
                                        .rounded(px(7.5))
                                        .flex_shrink_0()
                                        .bg(logo_badge_bg)
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .child(icons::agent_brand_logo(
                                            brand_id,
                                            item.is_terminal,
                                            16.0,
                                            theme.fg,
                                            theme.fg_muted,
                                        )),
                                )
                                .child(
                                    view()
                                        .flex_col()
                                        .items_start()
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .gap(px(2.5))
                                        .child(
                                            text(display_title)
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            text(meta_line)
                                                .text_size(px(11.0))
                                                .text_color(theme.fg_muted)
                                                .truncate(),
                                        ),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(secondary_btn(
                            locale.tr("Restore & open", "恢复并打开", "還原並開啟"),
                            None,
                            restoring,
                            false,
                            26.0,
                            theme,
                            move || {
                                b_ro.send(SettingsCommand::RestoreArchivedSessionAndOpen(
                                    id_restore_open.clone(),
                                ));
                            },
                        ))
                        .child(ghost_btn(
                            if restoring {
                                locale.tr("Restoring", "恢复中", "還原中")
                            } else {
                                locale.tr("Restore", "恢复", "還原")
                            },
                            None,
                            false,
                            restoring,
                            26.0,
                            theme,
                            move || {
                                b_r.send(SettingsCommand::RestoreArchivedSession(
                                    id_restore.clone(),
                                ));
                            },
                        ))
                        .child(icon_btn(
                            icons::trash(),
                            26.0,
                            12.0,
                            theme.danger,
                            restoring,
                            theme,
                            move || {
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ArchivedConfirmDeleteSession {
                                        id: id_del.clone(),
                                        title: title_del.clone(),
                                    },
                                ));
                            },
                        )),
                ),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_archived_group_tree(
    group: &ArchivedGroupItem,
    indent: f32,
    query: &str,
    sort_order: ArchivedSortOrder,
    pending_restore_ids: &BTreeSet<String>,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let key = ArchivedSelectionKey::Group(group.id.clone());
    let selected = signals.archived_selected.get().contains(&key);
    let force_expand = !query.is_empty();
    let expanded = force_expand || signals.archived_expanded.get().contains(&group.id);
    let restoring = group_has_pending_restore(group, pending_restore_ids);
    let gid_exp = group.id.clone();
    let key_toggle = key.clone();
    let gid_restore = group.id.clone();
    let gid_del = group.id.clone();
    let gname_del = group.name.clone();
    let gcount = group.sessions.len();
    let b_restore = bridge.clone();

    let row_bg = if selected {
        theme.tinted_surface(theme.primary)
    } else {
        theme.surface_subtle
    };
    let hover_bg = mix_hsla(row_bg, theme.fg, if theme.dark { 0.05 } else { 0.03 });

    let mut container = view()
        .flex_col()
        .w_full()
        .gap(px(4.0))
        .pl(px(indent))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(12.0))
                .rounded(px(10.0))
                .bg(row_bg)
                .transition_colors()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(render_archived_checkbox(
                            selected,
                            row_bg,
                            theme,
                            move || {
                                let mut set = signals.archived_selected.get_untracked();
                                if !set.remove(&key_toggle) {
                                    set.insert(key_toggle.clone());
                                }
                                signals.archived_selected.set(set);
                            },
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let mut set = signals.archived_expanded.get_untracked();
                                    if !set.remove(&gid_exp) {
                                        set.insert(gid_exp.clone());
                                    }
                                    signals.archived_expanded.set(set);
                                })
                                .flex_row()
                                .items_center()
                                .justify_start()
                                .gap(px(8.0))
                                .py(px(9.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .cursor_pointer()
                                .child(
                                    view()
                                        .size(px(22.0))
                                        .flex_shrink_0()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg(if expanded {
                                                icons::chevron_down()
                                            } else {
                                                icons::chevron_right()
                                            })
                                            .size(px(12.0))
                                            .flex_shrink_0()
                                            .text_color(theme.fg_muted),
                                        ),
                                )
                                .child(
                                    view()
                                        .size(px(26.0))
                                        .rounded(px(7.0))
                                        .flex_shrink_0()
                                        .bg(theme.tinted_surface(theme.info))
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg(icons::layers())
                                                .size(px(14.0))
                                                .flex_shrink_0()
                                                .text_color(theme.info),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_col()
                                        .items_start()
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .gap(px(2.0))
                                        .child(
                                            text(group.name.clone())
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            text(format!(
                                                "{} · {} · {} {}",
                                                group.project_name,
                                                locale.tr_fmt(
                                                    "{n} session(s)",
                                                    "{n} 个会话",
                                                    "{n} 個工作階段",
                                                    &[("n", gcount.to_string())]
                                                ),
                                                locale.tr("Archived", "归档于", "封存於"),
                                                group.archived_at_label
                                            ))
                                            .text_size(px(11.0))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                        ),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(ghost_btn(
                            if restoring {
                                locale.tr("Restoring", "恢复中", "還原中")
                            } else {
                                locale.tr("Restore", "恢复", "還原")
                            },
                            None,
                            false,
                            restoring,
                            26.0,
                            theme,
                            move || {
                                b_restore.send(SettingsCommand::RestoreArchivedGroup(
                                    gid_restore.clone(),
                                ))
                            },
                        ))
                        .child(icon_btn(
                            icons::trash(),
                            26.0,
                            12.0,
                            theme.danger,
                            restoring,
                            theme,
                            move || {
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ArchivedConfirmDeleteGroup {
                                        id: gid_del.clone(),
                                        name: gname_del.clone(),
                                        session_count: gcount,
                                    },
                                ));
                            },
                        )),
                ),
        );

    if expanded {
        let child_q = if group_self_matches_archived_query(query, group) {
            ""
        } else {
            query
        };
        let mut child_sessions: Vec<_> = group
            .sessions
            .iter()
            .filter(|s| session_matches_archived_query(child_q, s))
            .collect();
        child_sessions.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });
        for s in child_sessions {
            container = container.child(render_archived_session_row(
                s,
                20.0,
                pending_restore_ids,
                locale,
                signals,
                theme,
                bridge.clone(),
            ));
        }
    }

    container.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_archived_folder_tree(
    folder: &ArchivedFolderItem,
    indent: f32,
    query: &str,
    sort_order: ArchivedSortOrder,
    pending_restore_ids: &BTreeSet<String>,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let key = ArchivedSelectionKey::Folder(folder.id.clone());
    let selected = signals.archived_selected.get().contains(&key);
    let force_expand = !query.is_empty();
    let expanded = force_expand || signals.archived_expanded.get().contains(&folder.id);
    let restoring = folder_has_pending_restore(folder, pending_restore_ids);
    let fid_exp = folder.id.clone();
    let key_toggle = key.clone();
    let fid_restore = folder.id.clone();
    let fid_del = folder.id.clone();
    let fname_del = folder.name.clone();
    let scount = folder_session_count(folder);
    let b_restore = bridge.clone();

    let row_bg = if selected {
        theme.tinted_surface(theme.primary)
    } else {
        theme.surface_subtle
    };
    let hover_bg = mix_hsla(row_bg, theme.fg, if theme.dark { 0.05 } else { 0.03 });

    let mut container = view()
        .flex_col()
        .w_full()
        .gap(px(4.0))
        .pl(px(indent))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(12.0))
                .rounded(px(10.0))
                .bg(row_bg)
                .transition_colors()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(render_archived_checkbox(
                            selected,
                            row_bg,
                            theme,
                            move || {
                                let mut set = signals.archived_selected.get_untracked();
                                if !set.remove(&key_toggle) {
                                    set.insert(key_toggle.clone());
                                }
                                signals.archived_selected.set(set);
                            },
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let mut set = signals.archived_expanded.get_untracked();
                                    if !set.remove(&fid_exp) {
                                        set.insert(fid_exp.clone());
                                    }
                                    signals.archived_expanded.set(set);
                                })
                                .flex_row()
                                .items_center()
                                .justify_start()
                                .gap(px(8.0))
                                .py(px(9.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .cursor_pointer()
                                .child(
                                    view()
                                        .size(px(22.0))
                                        .flex_shrink_0()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg(if expanded {
                                                icons::chevron_down()
                                            } else {
                                                icons::chevron_right()
                                            })
                                            .size(px(12.0))
                                            .flex_shrink_0()
                                            .text_color(theme.fg_muted),
                                        ),
                                )
                                .child(
                                    view()
                                        .size(px(26.0))
                                        .rounded(px(7.0))
                                        .flex_shrink_0()
                                        .bg(theme.tinted_surface(theme.warning))
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg(icons::folder())
                                                .size(px(14.0))
                                                .flex_shrink_0()
                                                .text_color(theme.warning),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_col()
                                        .items_start()
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .gap(px(2.0))
                                        .child(
                                            text(folder.name.clone())
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        )
                                        .child(
                                            text(format!(
                                                "{} · {} · {} {}",
                                                folder.project_name,
                                                locale.tr_fmt(
                                                    "{n} session(s)",
                                                    "{n} 个会话",
                                                    "{n} 個工作階段",
                                                    &[("n", scount.to_string())]
                                                ),
                                                locale.tr("Archived", "归档于", "封存於"),
                                                folder.archived_at_label
                                            ))
                                            .text_size(px(11.0))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                        ),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(ghost_btn(
                            if restoring {
                                locale.tr("Restoring", "恢复中", "還原中")
                            } else {
                                locale.tr("Restore", "恢复", "還原")
                            },
                            None,
                            false,
                            restoring,
                            26.0,
                            theme,
                            move || {
                                b_restore.send(SettingsCommand::RestoreArchivedFolder(
                                    fid_restore.clone(),
                                ))
                            },
                        ))
                        .child(icon_btn(
                            icons::trash(),
                            26.0,
                            12.0,
                            theme.danger,
                            restoring,
                            theme,
                            move || {
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ArchivedConfirmDeleteFolder {
                                        id: fid_del.clone(),
                                        name: fname_del.clone(),
                                        session_count: scount,
                                    },
                                ));
                            },
                        )),
                ),
        );

    if expanded {
        let child_q = if folder_self_matches_archived_query(query, folder) {
            ""
        } else {
            query
        };
        let mut child_folders: Vec<_> = folder
            .folders
            .iter()
            .filter(|f| folder_matches_archived_query(child_q, f))
            .collect();
        let mut child_groups: Vec<_> = folder
            .groups
            .iter()
            .filter(|g| group_matches_archived_query(child_q, g))
            .collect();
        let mut child_sessions: Vec<_> = folder
            .sessions
            .iter()
            .filter(|s| session_matches_archived_query(child_q, s))
            .collect();
        child_folders.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });
        child_groups.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });
        child_sessions.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });
        for sub in child_folders {
            container = container.child(render_archived_folder_tree(
                sub,
                20.0,
                child_q,
                sort_order,
                pending_restore_ids,
                locale,
                signals,
                theme,
                bridge.clone(),
            ));
        }
        for grp in child_groups {
            container = container.child(render_archived_group_tree(
                grp,
                20.0,
                child_q,
                sort_order,
                pending_restore_ids,
                locale,
                signals,
                theme,
                bridge.clone(),
            ));
        }
        for s in child_sessions {
            container = container.child(render_archived_session_row(
                s,
                20.0,
                pending_restore_ids,
                locale,
                signals,
                theme,
                bridge.clone(),
            ));
        }
    }

    container.into_element()
}

pub fn render_archived_page(
    snap_sig: Signal<SettingsSnapshot>,
    stacked_sig: Memo<bool>,
    locale: SettingsLocale,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let b_auto_card = bridge.clone();
    let auto_card = dynamic(move || {
        let snap = snap_sig.get();
        let stacked = stacked_sig.get();
        let arch = &snap.archived;
        let auto_days = snap.session.auto_archive_after_days;
        let auto_expanded = signals.archived_auto_expanded.get();

        let auto_status_text = match auto_days {
            None => locale.tr("Off", "已关闭", "已關閉").to_string(),
            Some(d) => locale.tr_fmt(
                "After {d} days",
                "{d} 天无活动后归档",
                "{d} 天無活動後封存",
                &[("d", d.to_string())],
            ),
        };
        let mut auto_rows = vec![setting_row(
            locale.tr(
                "Auto-archive inactive sessions",
                "自动归档非活跃会话",
                "自動封存非活躍工作階段",
            ),
            Some(
                locale
                    .tr(
                        "Automatically archive top-level sessions that have been inactive. Pinned or active turns are never touched.",
                        "自动归档长时间无活动的顶层会话。置顶会话与正在运行的会话不会被归档。",
                        "自動封存長時間無活動的頂層工作階段。置頂與執行中的工作階段不會被封存。",
                    )
                    .to_string(),
            ),
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_badge(
                    auto_status_text,
                    if auto_days.is_some() {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                ))
                .child(ghost_btn(
                    if auto_expanded {
                        locale.tr("Hide", "收起", "收合")
                    } else {
                        locale.tr("Configure", "配置", "設定")
                    },
                    Some(if auto_expanded {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    }),
                    false,
                    false,
                    28.0,
                    theme,
                    move || signals.archived_auto_expanded.set(!auto_expanded),
                ))
                .into_element(),
            stacked,
            is_highlighted(
                signals,
                locale.tr("Archived sessions", "已归档会话", "已封存工作階段"),
            ),
            theme,
        )];

        if let Some(status_text) = arch.auto_archive_status_text.as_ref() {
            auto_rows.push(
                view()
                    .px(px(16.0))
                    .pb(px(10.0))
                    .child(
                        text(status_text.clone())
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                    )
                    .into_element(),
            );
        }

        if auto_expanded {
            let day_choices: [Option<u8>; 5] = [None, Some(7), Some(14), Some(30), Some(90)];
            let active_idx = day_choices
                .iter()
                .position(|c| *c == auto_days)
                .unwrap_or(0);
            let b_auto = b_auto_card.clone();
            auto_rows.push(card_block(
                segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("Off", "关闭", "關閉")),
                        SegmentItem::text(locale.tr("7d", "7 天", "7 天")),
                        SegmentItem::text(locale.tr("14d", "14 天", "14 天")),
                        SegmentItem::text(locale.tr("30d", "30 天", "30 天")),
                        SegmentItem::text(locale.tr("90d", "90 天", "90 天")),
                    ],
                    active_idx,
                    true,
                    30.0,
                    false,
                    theme,
                    move |idx| {
                        let chosen = day_choices.get(idx).copied().flatten();
                        b_auto.send(SettingsCommand::SetAutoArchiveAfterDays(chosen));
                    },
                ),
                false,
                theme,
            ));
        }

        settings_card(
            Some(locale.tr("Auto-archive", "自动归档策略", "自動封存策略")),
            None,
            None,
            auto_rows,
            theme,
        )
    })
    .into_element();

    let count_pill = dynamic(move || {
        let snap = snap_sig.get();
        let arch = &snap.archived;
        muted_pill(
            locale.tr_fmt(
                "{s} sessions · {c} containers",
                "{s} 个会话 · {c} 个容器",
                "{s} 個工作階段 · {c} 個容器",
                &[
                    ("s", arch.total_session_count.to_string()),
                    ("c", arch.total_container_count.to_string()),
                ],
            ),
            false,
            theme,
        )
    })
    .into_element();

    // Keep the search field stably mounted so typing never loses focus.
    let search_input = view().flex_1().min_w(px(180.0)).child(text_field(
        move || signals.archived_search.get(),
        locale.tr("Search archived items…", "搜索归档项…", "搜尋封存項目…"),
        false,
        false,
        false,
        None,
        theme,
        move |v| signals.archived_search.set(v),
    ));

    let filter_dropdowns = dynamic(move || {
        let snap = snap_sig.get();
        let arch = &snap.archived;
        let proj_filter = signals.archived_project_filter.get();
        let sort_order = signals.archived_sort.get();

        let mut proj_opts = vec![DropdownOption::new(
            "",
            locale.tr("All projects", "全部项目", "全部專案"),
        )];
        for p in &arch.projects {
            proj_opts.push(DropdownOption::new(p.id.clone(), p.name.clone()));
        }
        let proj_label = proj_filter
            .as_deref()
            .and_then(|id| arch.projects.iter().find(|p| p.id == id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| {
                locale
                    .tr("All projects", "全部项目", "全部專案")
                    .to_string()
            });

        let sort_opts = vec![
            DropdownOption::new(
                "archived",
                locale.tr("Archived time", "按归档时间", "依封存時間"),
            ),
            DropdownOption::new(
                "active",
                locale.tr("Last active", "按最后活跃", "依最後活躍"),
            ),
            DropdownOption::new(
                "created",
                locale.tr("Created time", "按创建时间", "依建立時間"),
            ),
        ];
        let (sort_key, sort_label) = match sort_order {
            ArchivedSortOrder::ArchivedAt => (
                "archived",
                locale.tr("Archived time", "按归档时间", "依封存時間"),
            ),
            ArchivedSortOrder::LastActiveAt => (
                "active",
                locale.tr("Last active", "按最后活跃", "依最後活躍"),
            ),
            ArchivedSortOrder::CreatedAt => (
                "created",
                locale.tr("Created time", "按创建时间", "依建立時間"),
            ),
        };

        view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(select_dropdown(
                "archived-project-filter",
                proj_label,
                proj_filter.as_deref().unwrap_or(""),
                proj_opts,
                false,
                false,
                150.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    signals
                        .archived_project_filter
                        .set((!v.is_empty()).then_some(v));
                },
            ))
            .child(select_dropdown(
                "archived-sort-order",
                sort_label,
                sort_key,
                sort_opts,
                false,
                false,
                140.0,
                signals.open_dropdown,
                signals.dropdown_search,
                locale,
                theme,
                move |v| {
                    let next = match v.as_str() {
                        "active" => ArchivedSortOrder::LastActiveAt,
                        "created" => ArchivedSortOrder::CreatedAt,
                        _ => ArchivedSortOrder::ArchivedAt,
                    };
                    signals.archived_sort.set(next);
                },
            ))
            .into_element()
    })
    .into_element();

    let b_list = bridge.clone();
    let list_body = dynamic(move || {
        let snap = snap_sig.get();
        let arch = &snap.archived;
        let q = signals.archived_search.get().trim().to_lowercase();
        let proj_filter = signals.archived_project_filter.get();
        let type_filter = signals.archived_type_filter.get();
        let sort_order = signals.archived_sort.get();

        let type_idx = match type_filter {
            ArchivedTypeFilter::All => 0,
            ArchivedTypeFilter::Folders => 1,
            ArchivedTypeFilter::Groups => 2,
            ArchivedTypeFilter::Sessions => 3,
        };

        let mut folders: Vec<_> = if matches!(
            type_filter,
            ArchivedTypeFilter::All | ArchivedTypeFilter::Folders
        ) {
            arch.folders
                .iter()
                .filter(|f| {
                    proj_filter
                        .as_ref()
                        .is_none_or(|pid| f.project_id.as_deref() == Some(pid.as_str()))
                })
                .filter(|f| folder_matches_archived_query(&q, f))
                .collect()
        } else {
            Vec::new()
        };
        let mut groups: Vec<_> = if matches!(
            type_filter,
            ArchivedTypeFilter::All | ArchivedTypeFilter::Groups
        ) {
            arch.groups
                .iter()
                .filter(|g| {
                    proj_filter
                        .as_ref()
                        .is_none_or(|pid| g.project_id.as_deref() == Some(pid.as_str()))
                })
                .filter(|g| group_matches_archived_query(&q, g))
                .collect()
        } else {
            Vec::new()
        };
        let mut sessions: Vec<_> = if matches!(
            type_filter,
            ArchivedTypeFilter::All | ArchivedTypeFilter::Sessions
        ) {
            arch.sessions
                .iter()
                .filter(|s| {
                    proj_filter
                        .as_ref()
                        .is_none_or(|pid| s.project_id.as_deref() == Some(pid.as_str()))
                })
                .filter(|s| session_matches_archived_query(&q, s))
                .collect()
        } else {
            Vec::new()
        };

        folders.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });
        groups.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });
        sessions.sort_by(|x, y| {
            archived_sort_timestamp(
                sort_order,
                y.archived_at_ms,
                y.active_at_ms,
                y.created_at_ms,
            )
            .cmp(&archived_sort_timestamp(
                sort_order,
                x.archived_at_ms,
                x.active_at_ms,
                x.created_at_ms,
            ))
        });

        let mut visible_keys: Vec<ArchivedSelectionKey> = Vec::new();
        for f in &folders {
            visible_keys.push(ArchivedSelectionKey::Folder(f.id.clone()));
        }
        for g in &groups {
            visible_keys.push(ArchivedSelectionKey::Group(g.id.clone()));
        }
        for s in &sessions {
            visible_keys.push(ArchivedSelectionKey::Session(s.id.clone()));
        }

        let selected_set = signals.archived_selected.get();
        let all_selected =
            !visible_keys.is_empty() && visible_keys.iter().all(|k| selected_set.contains(k));
        let keys_for_all = visible_keys.clone();

        let b_ref = b_list.clone();
        let total_sessions = arch.total_session_count;
        let total_containers = arch.total_container_count;

        let mut col = view().flex_col().w_full().gap(px(10.0)).child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("All", "全部", "全部")),
                        SegmentItem::text(locale.tr("Folders", "文件夹", "資料夾")),
                        SegmentItem::text(locale.tr("Groups", "会话组", "群組")),
                        SegmentItem::text(locale.tr("Sessions", "会话", "工作階段")),
                    ],
                    type_idx,
                    true,
                    28.0,
                    false,
                    theme,
                    move |idx| {
                        let next = match idx {
                            1 => ArchivedTypeFilter::Folders,
                            2 => ArchivedTypeFilter::Groups,
                            3 => ArchivedTypeFilter::Sessions,
                            _ => ArchivedTypeFilter::All,
                        };
                        signals.archived_type_filter.set(next);
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(ghost_btn(
                            if all_selected {
                                locale.tr("Deselect all", "取消全选", "取消全選")
                            } else {
                                locale.tr("Select all", "全选", "全選")
                            },
                            None,
                            all_selected,
                            visible_keys.is_empty(),
                            28.0,
                            theme,
                            move || {
                                if all_selected {
                                    signals.archived_selected.set(Default::default());
                                } else {
                                    signals
                                        .archived_selected
                                        .set(keys_for_all.iter().cloned().collect());
                                }
                            },
                        ))
                        .child(ghost_btn(
                            locale.tr("Refresh", "刷新", "重新整理"),
                            Some(icons::refresh()),
                            false,
                            arch.loading,
                            28.0,
                            theme,
                            move || b_ref.send(SettingsCommand::RefreshArchived),
                        ))
                        .child(danger_btn(
                            locale.tr("Delete all", "全部删除", "全部刪除"),
                            Some(icons::trash()),
                            false,
                            total_sessions == 0 && total_containers == 0,
                            28.0,
                            theme,
                            move || {
                                signals.active_modal.set(Some(
                                    ActiveSettingsModal::ArchivedConfirmDeleteAll {
                                        session_count: total_sessions,
                                        container_count: total_containers,
                                    },
                                ));
                            },
                        )),
                ),
        );

        if let Some(err) = arch.error.as_deref() {
            col = col.child(callout_banner(
                icons::alert_triangle(),
                err,
                theme.danger,
                None,
                theme,
            ));
        }

        if !selected_set.is_empty() {
            let sel_count = selected_set.len();
            let sel_vec: Vec<_> = selected_set.iter().cloned().collect();
            let b_batch_restore = b_list.clone();
            col = col.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(theme.tinted_surface(theme.primary))
                    .child(
                        text(locale.tr_fmt(
                            "{n} selected",
                            "已选择 {n} 项",
                            "已選取 {n} 項",
                            &[("n", sel_count.to_string())],
                        ))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(primary_btn(
                                locale.tr("Restore selected", "恢复所选", "還原所選"),
                                None,
                                false,
                                28.0,
                                theme,
                                move || {
                                    signals.archived_selected.set(Default::default());
                                    b_batch_restore.send(SettingsCommand::RestoreSelectedArchived(
                                        sel_vec.clone(),
                                    ));
                                },
                            ))
                            .child(danger_btn(
                                locale.tr("Delete selected", "删除所选", "刪除所選"),
                                None,
                                true,
                                false,
                                28.0,
                                theme,
                                move || {
                                    signals.active_modal.set(Some(
                                        ActiveSettingsModal::ArchivedConfirmDeleteSelected {
                                            count: sel_count,
                                        },
                                    ));
                                },
                            ))
                            .child(ghost_btn(
                                locale.tr("Clear", "取消", "取消"),
                                None,
                                false,
                                false,
                                28.0,
                                theme,
                                move || signals.archived_selected.set(Default::default()),
                            )),
                    ),
            );
        }

        if folders.is_empty() && groups.is_empty() && sessions.is_empty() {
            let empty_msg = if arch.loading {
                locale.tr(
                    "Loading archived items…",
                    "正在加载归档列表…",
                    "正在載入封存清單…",
                )
            } else if !q.is_empty()
                || proj_filter.is_some()
                || type_filter != ArchivedTypeFilter::All
            {
                locale.tr(
                    "No archived items match the current filters.",
                    "没有符合当前筛选条件的归档项。",
                    "沒有符合目前篩選條件的封存項目。",
                )
            } else {
                locale.tr(
                    "No archived sessions, groups, or folders.",
                    "暂无已归档的会话、会话组或文件夹。",
                    "暫無已封存的工作階段、群組或資料夾。",
                )
            };
            col = col.child(
                view()
                    .w_full()
                    .py(px(28.0))
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::archive())
                            .size(px(20.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(empty_msg)
                            .text_size(px(12.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        } else {
            let mut tree = view().flex_col().w_full().gap(px(5.0));
            for f in folders {
                tree = tree.child(render_archived_folder_tree(
                    f,
                    0.0,
                    &q,
                    sort_order,
                    &arch.pending_restore_ids,
                    locale,
                    signals,
                    theme,
                    b_list.clone(),
                ));
            }
            for g in groups {
                tree = tree.child(render_archived_group_tree(
                    g,
                    0.0,
                    &q,
                    sort_order,
                    &arch.pending_restore_ids,
                    locale,
                    signals,
                    theme,
                    b_list.clone(),
                ));
            }
            for s in sessions {
                tree = tree.child(render_archived_session_row(
                    s,
                    0.0,
                    &arch.pending_restore_ids,
                    locale,
                    signals,
                    theme,
                    b_list.clone(),
                ));
            }
            col = col.child(tree);
        }

        if arch.has_more {
            let b_more = b_list.clone();
            let loading_more = arch.loading_more || arch.loading;
            col = col.child(
                view()
                    .w_full()
                    .pt(px(4.0))
                    .flex_row()
                    .justify_center()
                    .child(secondary_btn(
                        if arch.loading_more {
                            locale.tr("Loading more", "正在加载更多", "正在載入更多")
                        } else {
                            locale.tr("Load more", "加载更多", "載入更多")
                        },
                        None,
                        loading_more,
                        true,
                        30.0,
                        theme,
                        move || b_more.send(SettingsCommand::LoadMoreArchived),
                    )),
            );
        }

        col.into_element()
    })
    .into_element();

    let archive_card = settings_card(
        Some(locale.tr("Archived items", "归档列表", "封存清單")),
        None,
        Some(count_pill),
        vec![card_block(
            view()
                .flex_col()
                .w_full()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(search_input)
                        .child(filter_dropdowns),
                )
                .child(list_body)
                .into_element(),
            false,
            theme,
        )],
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(auto_card)
        .child(archive_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 7. Helper AI
// ---------------------------------------------------------------------------

pub fn render_helper_ai_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let helper = &snap.helper_ai;
    let cat = &snap.helper_ai_catalog;

    let src_idx = match helper.source {
        HelperAiSource::Off => 0,
        HelperAiSource::Gateway => 1,
        HelperAiSource::Provider => 2,
        HelperAiSource::AgentAccount => 3,
    };
    let b_src = bridge.clone();
    let title = locale.tr("Helper AI", "辅助 AI", "輔助 AI");

    let mut source_rows = vec![setting_row(
        locale.tr("Model source", "模型来源", "模型來源"),
        Some(
            locale
                .tr(
                    "Choose where built-in one-shot helpers (draft polish, commit messages) send requests.",
                    "选择内置单次辅助功能（草稿润色、生成提交信息等）使用的模型来源。",
                    "選擇內建單次輔助功能（草稿潤飾、產生提交訊息等）使用的模型來源。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text(locale.tr("Off", "关闭", "關閉")),
                SegmentItem::text(locale.tr("Model Gateway", "模型网关", "模型閘道")),
                SegmentItem::text(locale.tr("Provider", "供应商", "供應商")),
                SegmentItem::text(locale.tr("Agent CLI", "本机 Agent", "本機 Agent")),
            ],
            src_idx,
            true,
            30.0,
            false,
            theme,
            move |idx| {
                let src = match idx {
                    1 => HelperAiSource::Gateway,
                    2 => HelperAiSource::Provider,
                    3 => HelperAiSource::AgentAccount,
                    _ => HelperAiSource::Off,
                };
                b_src.send(SettingsCommand::SetHelperAiSource(src));
            },
        ),
        stacked,
        is_highlighted(signals, title),
        theme,
    )];

    if let Some(err) = &cat.error {
        source_rows.push(card_block(
            callout_banner(icons::alert_triangle(), err, theme.warning, None, theme),
            false,
            theme,
        ));
    }

    match helper.source {
        HelperAiSource::Off => {}
        HelperAiSource::Gateway => {
            if cat.loaded && !cat.gateway_running {
                source_rows.push(card_block(
                    callout_banner(
                        icons::info(),
                        locale.tr(
                            "Model Gateway is currently stopped. Start it in Management to use gateway models.",
                            "模型网关当前未运行，请先在管理中心启动模型网关。",
                            "模型閘道目前未執行，請先於管理中心啟動模型閘道。",
                        ),
                        theme.warning,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                ));
            } else if cat.loaded && cat.gateway_models.is_empty() {
                source_rows.push(card_block(
                    callout_banner(
                        icons::info(),
                        locale.tr(
                            "The Model Gateway serves no models yet. Create a route group in the Config Center first.",
                            "模型网关尚未提供任何模型。请先在配置中心创建路由分组。",
                            "模型閘道尚未提供任何模型。請先在設定中心建立路由群組。",
                        ),
                        theme.fg_muted,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                ));
            }
            let gw_opts: Vec<DropdownOption> = cat
                .gateway_models
                .iter()
                .map(|m| DropdownOption::new(m.id.clone(), m.label.clone()))
                .collect();
            let sel_gw = helper.gateway_model.as_deref().unwrap_or("");
            let sel_gw_label = cat
                .gateway_models
                .iter()
                .find(|m| m.id == sel_gw)
                .map(|m| m.label.clone())
                .unwrap_or_else(|| {
                    if sel_gw.is_empty() {
                        locale
                            .tr("Select a model", "选择模型", "選擇模型")
                            .to_string()
                    } else {
                        sel_gw.to_string()
                    }
                });
            let b_gw = bridge.clone();
            source_rows.push(setting_row(
                locale.tr("Gateway model", "网关模型", "閘道模型"),
                None,
                select_dropdown(
                    "helper-ai-gw-model",
                    sel_gw_label,
                    sel_gw,
                    gw_opts,
                    true,
                    cat.gateway_models.is_empty(),
                    260.0,
                    signals.open_dropdown,
                    signals.dropdown_search,
                    locale,
                    theme,
                    move |v| {
                        b_gw.send(SettingsCommand::SetHelperAiGatewayModel(
                            (!v.is_empty()).then_some(v),
                        ));
                    },
                ),
                stacked,
                false,
                theme,
            ));
        }
        HelperAiSource::Provider => {
            let prov_opts: Vec<DropdownOption> = cat
                .providers
                .iter()
                .map(|p| DropdownOption::new(p.id.clone(), p.name.clone()))
                .collect();
            let sel_prov_id = helper.provider_profile_id.as_deref().unwrap_or("");
            let matched_prov = cat.providers.iter().find(|p| p.id == sel_prov_id);
            if cat.providers_loaded && !sel_prov_id.is_empty() && matched_prov.is_none() {
                source_rows.push(card_block(
                    callout_banner(
                        icons::alert_triangle(),
                        locale.tr(
                            "The saved provider profile no longer exists. Pick another provider below.",
                            "之前选择的供应商已不存在，请在下方重新选择。",
                            "先前選擇的供應商已不存在，請於下方重新選擇。",
                        ),
                        theme.warning,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                ));
            }
            if cat.providers_loaded && cat.providers.is_empty() {
                source_rows.push(card_block(
                    callout_banner(
                        icons::info(),
                        locale.tr(
                            "No Provider is configured yet. Add one in the Config Center first.",
                            "尚未配置任何供应商。请先在配置中心添加。",
                            "尚未設定任何供應商。請先在設定中心新增。",
                        ),
                        theme.fg_muted,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                ));
            }
            let sel_prov_label = matched_prov.map(|p| p.name.clone()).unwrap_or_else(|| {
                locale
                    .tr("Select a provider", "选择供应商", "選擇供應商")
                    .to_string()
            });
            let b_prov = bridge.clone();
            source_rows.push(setting_row(
                locale.tr("Provider", "模型供应商", "模型供應商"),
                None,
                select_dropdown(
                    "helper-ai-provider",
                    sel_prov_label,
                    sel_prov_id,
                    prov_opts,
                    true,
                    cat.providers.is_empty(),
                    240.0,
                    signals.open_dropdown,
                    signals.dropdown_search,
                    locale,
                    theme,
                    move |v| {
                        b_prov.send(SettingsCommand::SetHelperAiProviderProfile(
                            (!v.is_empty()).then_some(v),
                        ));
                    },
                ),
                stacked,
                false,
                theme,
            ));

            let model_opts: Vec<DropdownOption> = matched_prov
                .map(|p| {
                    p.models
                        .iter()
                        .map(|m| DropdownOption::new(m.clone(), m.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let sel_model = helper.provider_model.as_deref().unwrap_or("");
            let sel_model_label = if sel_model.is_empty() {
                locale
                    .tr("Select a model", "选择模型", "選擇模型")
                    .to_string()
            } else {
                sel_model.to_string()
            };
            let b_pm = bridge.clone();
            source_rows.push(setting_row(
                locale.tr("Model", "模型", "模型"),
                None,
                select_dropdown(
                    "helper-ai-provider-model",
                    sel_model_label,
                    sel_model,
                    model_opts.clone(),
                    true,
                    model_opts.is_empty(),
                    240.0,
                    signals.open_dropdown,
                    signals.dropdown_search,
                    locale,
                    theme,
                    move |v| {
                        b_pm.send(SettingsCommand::SetHelperAiProviderModel(
                            (!v.is_empty()).then_some(v),
                        ));
                    },
                ),
                stacked,
                false,
                theme,
            ));
        }
        HelperAiSource::AgentAccount => {
            let agent_opts: Vec<DropdownOption> = cat
                .agents
                .iter()
                .map(|a| DropdownOption::new(a.id.clone(), a.label.clone()))
                .collect();
            let sel_agent_id = helper.agent_id.as_deref().unwrap_or("");
            let matched_agent = cat.agents.iter().find(|a| a.id == sel_agent_id);
            if cat.agents_loaded && !sel_agent_id.is_empty() && matched_agent.is_none() {
                source_rows.push(card_block(
                    callout_banner(
                        icons::alert_triangle(),
                        locale.tr(
                            "The selected local Agent CLI is not currently available. Pick another installed Agent below.",
                            "之前选择的本机 Agent CLI 当前不可用，请在下方重新选择。",
                            "先前選擇的本機 Agent CLI 目前不可用，請於下方重新選擇。",
                        ),
                        theme.warning,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                ));
            }
            if cat.agents_loaded && cat.agents.is_empty() {
                source_rows.push(card_block(
                    callout_banner(
                        icons::info(),
                        locale.tr(
                            "No supported local Agent CLI (Claude Code, Codex, Gemini CLI, OpenCode) was found on this machine.",
                            "本机未检测到支持的 Agent CLI（Claude Code、Codex、Gemini CLI、OpenCode）。",
                            "本機未偵測到支援的 Agent CLI（Claude Code、Codex、Gemini CLI、OpenCode）。",
                        ),
                        theme.fg_muted,
                        None,
                        theme,
                    ),
                    false,
                    theme,
                ));
            }
            let sel_agent_label = matched_agent.map(|a| a.label.clone()).unwrap_or_else(|| {
                if sel_agent_id.is_empty() {
                    locale
                        .tr("Select a local Agent", "选择本机 Agent", "選擇本機 Agent")
                        .to_string()
                } else {
                    sel_agent_id.to_string()
                }
            });
            let b_agent = bridge.clone();
            source_rows.push(setting_row(
                locale.tr("Local Agent", "本机 Agent", "本機 Agent"),
                Some(
                    locale
                        .tr(
                            "Uses your signed-in local CLI directly in one-shot mode without saving chat history.",
                            "直接使用已登录的本机 CLI 执行单次辅助任务，无需额外配 Key，也不写入会话历史。",
                            "直接使用已登入的本機 CLI 執行單次輔助任務，無需額外設定 Key，也不寫入對話歷史。",
                        )
                        .to_string(),
                ),
                select_dropdown(
                    "helper-ai-agent",
                    sel_agent_label,
                    sel_agent_id,
                    agent_opts,
                    false,
                    cat.agents.is_empty(),
                    240.0,
                    signals.open_dropdown,
                    signals.dropdown_search,
                    locale,
                    theme,
                    move |v| {
                        b_agent.send(SettingsCommand::SetHelperAiAgentId(
                            (!v.is_empty()).then_some(v),
                        ));
                    },
                ),
                stacked,
                false,
                theme,
            ));

            let default_model_label = locale
                .tr("CLI default", "CLI 默认模型", "CLI 預設模型")
                .to_string();
            let mut model_opts = vec![DropdownOption::new(
                String::new(),
                default_model_label.clone(),
            )];
            if let Some(agent) = matched_agent {
                for model in &agent.models {
                    if !model.trim().is_empty() {
                        model_opts.push(DropdownOption::new(model.clone(), model.clone()));
                    }
                }
            }
            let sel_model = helper.agent_model.as_deref().unwrap_or("");
            let sel_model_label = if sel_model.is_empty() {
                default_model_label
            } else {
                sel_model.to_string()
            };
            let b_am = bridge.clone();
            source_rows.push(setting_row(
                locale.tr("Model (optional)", "模型（可选）", "模型（選填）"),
                None,
                select_dropdown(
                    "helper-ai-agent-model",
                    sel_model_label,
                    sel_model,
                    model_opts,
                    true,
                    matched_agent.is_none(),
                    240.0,
                    signals.open_dropdown,
                    signals.dropdown_search,
                    locale,
                    theme,
                    move |v| {
                        b_am.send(SettingsCommand::SetHelperAiAgentModel(
                            (!v.is_empty()).then_some(v),
                        ));
                    },
                ),
                stacked,
                false,
                theme,
            ));
        }
    }

    let b_refresh = bridge.clone();
    let source_card = settings_card(
        Some(locale.tr("Source", "模型配置", "模型設定")),
        None,
        Some(ghost_btn(
            locale.tr("Refresh", "刷新", "重新整理"),
            Some(icons::refresh()),
            false,
            false,
            26.0,
            theme,
            move || b_refresh.send(SettingsCommand::RefreshHelperAiCatalog),
        )),
        source_rows,
        theme,
    );

    // -- Run options --
    let temp_choices: [u8; 5] = [0, 2, 5, 8, 10];
    let temp_idx = temp_choices
        .iter()
        .position(|t| *t == helper.temperature_tenths)
        .unwrap_or(1);
    let b_temp = bridge.clone();
    let temp_row = setting_row(
        locale.tr("Temperature", "采样温度", "採樣溫度"),
        Some(
            locale
                .tr(
                    "Lower values produce steadier, more deterministic helper output.",
                    "较低的温度可获得更稳定、确定性更高的辅助输出。",
                    "較低的溫度可獲得更穩定、確定性更高的輔助輸出。",
                )
                .to_string(),
        ),
        segmented_control(
            vec![
                SegmentItem::text("0.0"),
                SegmentItem::text("0.2"),
                SegmentItem::text("0.5"),
                SegmentItem::text("0.8"),
                SegmentItem::text("1.0"),
            ],
            temp_idx,
            true,
            28.0,
            false,
            theme,
            move |idx| {
                let t = temp_choices.get(idx).copied().unwrap_or(2);
                b_temp.send(SettingsCommand::SetHelperAiTemperatureTenths(t));
            },
        ),
        stacked,
        false,
        theme,
    );

    let tok_choices: [u32; 5] = [256, 512, 1024, 2048, 4096];
    let tok_idx = tok_choices
        .iter()
        .position(|t| *t == helper.max_output_tokens)
        .unwrap_or(2);
    let b_tok = bridge.clone();
    let tok_row = setting_row(
        locale.tr("Max output tokens", "最大输出 Token", "最大輸出 Token"),
        None,
        segmented_control(
            vec![
                SegmentItem::text("256"),
                SegmentItem::text("512"),
                SegmentItem::text("1024"),
                SegmentItem::text("2048"),
                SegmentItem::text("4096"),
            ],
            tok_idx,
            true,
            28.0,
            false,
            theme,
            move |idx| {
                let t = tok_choices.get(idx).copied().unwrap_or(1024);
                b_tok.send(SettingsCommand::SetHelperAiMaxOutputTokens(t));
            },
        ),
        stacked,
        false,
        theme,
    );

    let timeout = helper.timeout_secs;
    let b_tdec = bridge.clone();
    let b_tinc = bridge.clone();
    let timeout_row = setting_row(
        locale.tr("Timeout", "超时时间", "逾時時間"),
        None,
        number_stepper(
            format!("{timeout} s"),
            timeout > 5,
            timeout < 120,
            theme,
            move || {
                b_tdec.send(SettingsCommand::SetHelperAiTimeoutSecs(
                    timeout.saturating_sub(5).max(5),
                ));
            },
            move || {
                b_tinc.send(SettingsCommand::SetHelperAiTimeoutSecs(
                    (timeout + 5).min(120),
                ));
            },
        ),
        stacked,
        false,
        theme,
    );

    let inc_ctx = helper.include_project_context;
    let b_ctx = bridge.clone();
    let ctx_row = setting_row(
        locale.tr(
            "Include project context",
            "附带项目上下文",
            "附帶專案上下文",
        ),
        Some(
            locale
                .tr(
                    "Allow helpers to include CLAUDE.md / AGENTS.md instructions when relevant.",
                    "允许辅助功能在相关场景下附带 CLAUDE.md / AGENTS.md 项目说明。",
                    "允許輔助功能於相關情境下附帶 CLAUDE.md / AGENTS.md 專案說明。",
                )
                .to_string(),
        ),
        toggle_switch(inc_ctx, false, theme, move || {
            b_ctx.send(SettingsCommand::SetHelperAiIncludeProjectContext(!inc_ctx));
        }),
        stacked,
        false,
        theme,
    );

    let configured = helper.is_configured();
    let testing = matches!(snap.helper_ai_test, HelperAiTestSnapshot::Running);
    let b_test = bridge.clone();
    let mut run_rows = vec![
        temp_row,
        tok_row,
        timeout_row,
        ctx_row,
        setting_row(
            locale.tr("Connection test", "连通性测试", "連線測試"),
            Some(
                locale
                    .tr(
                        "Send a minimal \"Reply with OK\" prompt using the configuration above.",
                        "使用上述配置发送一次极简的“Reply with OK”测试请求。",
                        "使用上述設定傳送一次極簡的「Reply with OK」測試請求。",
                    )
                    .to_string(),
            ),
            primary_btn(
                if testing {
                    locale.tr("Testing", "测试中", "測試中")
                } else {
                    locale.tr("Test connection", "测试连接", "測試連線")
                },
                Some(icons::sparkles()),
                !configured || testing,
                30.0,
                theme,
                move || b_test.send(SettingsCommand::TestHelperAi),
            ),
            stacked,
            false,
            theme,
        ),
    ];

    match &snap.helper_ai_test {
        HelperAiTestSnapshot::Passed(msg) => {
            run_rows.push(card_block(
                callout_banner(icons::check_circle(), msg, theme.success, None, theme),
                false,
                theme,
            ));
        }
        HelperAiTestSnapshot::Failed(msg) => {
            run_rows.push(card_block(
                callout_banner(icons::x_circle(), msg, theme.danger, None, theme),
                false,
                theme,
            ));
        }
        HelperAiTestSnapshot::Idle | HelperAiTestSnapshot::Running => {}
    }

    run_rows.push(card_block(
        callout_banner(
            icons::info(),
            locale.tr(
                "Privacy: drafts are sent to the selected provider. Helper requests carry only the text a helper works on, and nothing is sent while the source is Off.",
                "隐私：草稿会发送给所选的供应商。辅助请求只包含该辅助功能处理的文本；来源为“关闭”时不会发送任何内容。",
                "隱私：草稿會傳送給所選的供應商。輔助請求只包含該輔助功能處理的文字；來源為「關閉」時不會傳送任何內容。",
            ),
            theme.fg_muted,
            None,
            theme,
        ),
        false,
        theme,
    ));

    let run_card = settings_card(
        Some(locale.tr("Run options", "运行参数", "執行參數")),
        None,
        None,
        run_rows,
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(source_card)
        .child(run_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 8. Bot
// ---------------------------------------------------------------------------

pub fn render_bot_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let bot_enabled = snap.bot_workspace_enabled;

    let b_enable = bridge.clone();
    let enable_title = locale.tr("Enable Bot", "启用 Bot", "啟用 Bot");
    let enable_card = settings_card(
        Some(locale.tr("Bot workspace", "Bot 工作区", "Bot 工作區")),
        Some(locale.tr(
            "Turn the Bot workspace entry on or off. You can re-enable it here anytime.",
            "控制是否启用 Bot 工作区入口；关闭后可随时在此重新开启。",
            "控制是否啟用 Bot 工作區入口；關閉後可隨時於此重新開啟。",
        )),
        None,
        vec![setting_row(
            enable_title,
            Some(
                locale
                    .tr(
                        "Enable the Bots sidebar mode switcher, Bot workbench, and session handoff to Bots.",
                        "启用左侧栏「项目 / Bots」模式切换、Bot 工作台及会话托管给 Bot 功能。",
                        "啟用左側邊欄「專案 / Bots」模式切換、Bot 工作台及工作階段託管給 Bot 功能。",
                    )
                    .to_string(),
            ),
            toggle_switch(bot_enabled, false, theme, move || {
                b_enable.send(SettingsCommand::SetBotWorkspaceEnabled(!bot_enabled));
            }),
            stacked,
            is_highlighted(signals, enable_title),
            theme,
        )],
        theme,
    );

    let show_worktrees = snap.show_bot_created_worktrees;
    let b_wt = bridge.clone();
    let wt_title = locale.tr(
        "Show Bot-created worktrees",
        "显示 Bot 创建的 Worktree",
        "顯示 Bot 建立的 Worktree",
    );
    let wt_row = setting_row(
        wt_title,
        Some(
            locale
                .tr(
                    "Display Git worktrees created by Bots inside the Projects sidebar.",
                    "在项目侧栏中显示由 Bot 自动创建的 Git Worktree。",
                    "在專案側邊欄中顯示由 Bot 自動建立的 Git Worktree。",
                )
                .to_string(),
        ),
        toggle_switch(show_worktrees, !bot_enabled, theme, move || {
            b_wt.send(SettingsCommand::SetShowBotCreatedWorktrees(!show_worktrees));
        }),
        stacked,
        is_highlighted(signals, wt_title),
        theme,
    );

    let show_unread = snap.bot_show_unread_badge;
    let b_unread = bridge.clone();
    let unread_title = locale.tr(
        "Show Bot unread badge",
        "显示 Bot 未读角标",
        "顯示 Bot 未讀角標",
    );
    let unread_row = setting_row(
        unread_title,
        Some(
            locale
                .tr(
                    "Show unread message counts on the Bots tab in the sidebar switcher.",
                    "在侧栏的「Bots」模式切换标签上显示未读消息数量角标。",
                    "在側邊欄的「Bots」模式切換分頁上顯示未讀訊息數量角標。",
                )
                .to_string(),
        ),
        toggle_switch(show_unread, !bot_enabled, theme, move || {
            b_unread.send(SettingsCommand::SetBotShowUnreadBadge(!show_unread));
        }),
        stacked,
        is_highlighted(signals, unread_title),
        theme,
    );

    let inspector_w = snap.bot_inspector_width.clamp(280, 560);
    let b_w_dec = bridge.clone();
    let b_w_inc = bridge.clone();
    let inspector_title = locale.tr(
        "Bot inspector width",
        "Bot 详情面板宽度",
        "Bot 詳情面板寬度",
    );
    let inspector_row = setting_row(
        inspector_title,
        Some(
            locale
                .tr(
                    "Default width of the right-hand Bot inspector drawer (20 px steps).",
                    "Bot 工作台右侧详情面板的默认宽度（280–560 px，每次增减 20 px）。",
                    "Bot 工作台右側詳情面板的預設寬度（280–560 px，每次增減 20 px）。",
                )
                .to_string(),
        ),
        number_stepper(
            format!("{inspector_w} px"),
            bot_enabled && inspector_w > 280,
            bot_enabled && inspector_w < 560,
            theme,
            move || {
                b_w_dec.send(SettingsCommand::SetBotInspectorWidth(
                    inspector_w.saturating_sub(20).max(280),
                ));
            },
            move || {
                b_w_inc.send(SettingsCommand::SetBotInspectorWidth(
                    (inspector_w + 20).min(560),
                ));
            },
        ),
        stacked,
        is_highlighted(signals, inspector_title),
        theme,
    );

    let has_bot_org = snap.bot_sidebar_has_organization;
    let b_reset_bot = bridge;
    let org_desc = if has_bot_org {
        locale.tr_fmt(
            "{pins} pinned item(s), {groups} custom group(s). Reset to clear pins, groups, tags, and custom drawer width.",
            "当前有 {pins} 个置顶项、{groups} 个自定义分组；重置将清空置顶、分组、标签与自定义面板宽度。",
            "目前有 {pins} 個釘選項目、{groups} 個自訂分組；重設將清除釘選、分組、標籤與自訂面板寬度。",
            &[
                ("pins", snap.bot_sidebar_pinned_count.to_string()),
                ("groups", snap.bot_sidebar_group_count.to_string()),
            ],
        )
    } else {
        locale
            .tr(
                "No custom Bot pins, groups, tags, or inspector width overrides.",
                "当前未设置自定义 Bot 置顶、分组、标签或详情面板宽度。",
                "目前未設定自訂 Bot 釘選、分組、標籤或詳情面板寬度。",
            )
            .to_string()
    };
    let bot_org_row = setting_row(
        locale.tr(
            "Reset Bot sidebar organization",
            "重置 Bot 侧栏布局",
            "重設 Bot 側邊欄配置",
        ),
        Some(org_desc),
        secondary_btn(
            locale.tr("Reset", "重置", "重設"),
            Some(icons::rotate_ccw()),
            !has_bot_org,
            true,
            30.0,
            theme,
            move || b_reset_bot.send(SettingsCommand::ResetBotSidebarOrganization),
        ),
        stacked,
        false,
        theme,
    );

    let prefs_card = settings_card(
        Some(locale.tr("Sidebar & layout", "侧栏与面板布局", "側邊欄與面板版面")),
        None,
        None,
        vec![wt_row, unread_row, inspector_row, bot_org_row],
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(enable_card)
        .child(prefs_card)
        .into_element()
}

// ---------------------------------------------------------------------------
// 9. Repo Hub
// ---------------------------------------------------------------------------

pub fn render_repo_hub_page(
    snap: &SettingsSnapshot,
    stacked: bool,
    signals: SettingsUiSignals,
    theme: SettingsTheme,
    bridge: Arc<SettingsBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let wb = &snap.workbench;

    let show_in_sidebar = !snap.repo_hub_sidebar_disabled;
    let b_show_repo = bridge.clone();
    let show_repo_title = locale.tr(
        "Show Repo Hub in sidebar",
        "在侧栏显示仓库中心",
        "在側邊欄顯示倉庫中心",
    );
    let show_repo_row = setting_row(
        show_repo_title,
        Some(
            locale
                .tr(
                    "Display Repo Hub in the left sidebar top navigation. Re-enable here after hiding it from the context menu.",
                    "在左侧栏顶部功能区显示仓库中心入口；通过右键菜单禁用后可在此重新开启。",
                    "在左側邊欄頂部功能區顯示倉庫中心入口；透過右鍵選單停用後可於此重新開啟。",
                )
                .to_string(),
        ),
        toggle_switch(show_in_sidebar, false, theme, move || {
            b_show_repo.send(SettingsCommand::SetRepoHubSidebarDisabled(show_in_sidebar));
        }),
        stacked,
        is_highlighted(signals, show_repo_title),
        theme,
    );

    let default_tab_opts = [
        (
            RepoHubDefaultTab::ChangeRequests,
            "change_requests",
            locale.tr("Pull Requests", "拉取请求", "拉取請求"),
        ),
        (
            RepoHubDefaultTab::Issues,
            "issues",
            locale.tr("Issues", "议题", "議題"),
        ),
        (
            RepoHubDefaultTab::CiRuns,
            "ci_runs",
            locale.tr("CI Runs", "CI 运行", "CI 執行"),
        ),
        (
            RepoHubDefaultTab::Releases,
            "releases",
            locale.tr("Releases", "发布版本", "發佈版本"),
        ),
        (
            RepoHubDefaultTab::Projects,
            "projects",
            locale.tr("Projects", "项目看板", "專案看板"),
        ),
        (
            RepoHubDefaultTab::Automation,
            "automation",
            locale.tr("Automation", "自动化", "自動化"),
        ),
    ];
    let (cur_tab_key, cur_tab_label) = default_tab_opts
        .iter()
        .find(|(tab, _, _)| *tab == wb.repo_hub_default_tab)
        .map(|(_, key, label)| (*key, *label))
        .unwrap_or(("change_requests", default_tab_opts[0].2));
    let tab_dropdown_opts: Vec<DropdownOption> = default_tab_opts
        .iter()
        .map(|(_, key, label)| DropdownOption::new(*key, *label))
        .collect();
    let b_default_tab = bridge.clone();
    let default_tab_title = locale.tr(
        "Default Repo Hub tab",
        "仓库中心默认标签页",
        "倉庫中心預設分頁",
    );
    let default_tab_row = setting_row(
        default_tab_title,
        Some(
            locale
                .tr(
                    "Choose which view opens first when entering Repo Hub from the sidebar.",
                    "从侧栏进入仓库中心时默认打开的标签页。",
                    "從側邊欄進入倉庫中心時預設開啟的分頁。",
                )
                .to_string(),
        ),
        select_dropdown(
            "repo-hub-default-tab",
            cur_tab_label,
            cur_tab_key,
            tab_dropdown_opts,
            false,
            false,
            190.0,
            signals.open_dropdown,
            signals.dropdown_search,
            locale,
            theme,
            move |val| {
                let next = match val.as_str() {
                    "issues" => RepoHubDefaultTab::Issues,
                    "ci_runs" => RepoHubDefaultTab::CiRuns,
                    "releases" => RepoHubDefaultTab::Releases,
                    "projects" => RepoHubDefaultTab::Projects,
                    "automation" => RepoHubDefaultTab::Automation,
                    _ => RepoHubDefaultTab::ChangeRequests,
                };
                b_default_tab.send(SettingsCommand::SetRepoHubDefaultTab(next));
            },
        ),
        stacked,
        is_highlighted(signals, default_tab_title),
        theme,
    );

    let entry_card = settings_card(
        Some(locale.tr("Sidebar & navigation", "侧栏与入口", "側邊欄與入口")),
        Some(locale.tr(
            "Control Repo Hub visibility in the sidebar and its default landing view.",
            "管理仓库中心在侧栏中的显示与默认进入页面。",
            "管理倉庫中心在側邊欄中的顯示與預設進入頁面。",
        )),
        None,
        vec![show_repo_row, default_tab_row],
        theme,
    );

    let composer_refs = wb.repo_hub_composer_references;
    let b_refs = bridge.clone();
    let refs_title = locale.tr(
        "Composer PR / Issue references",
        "输入框 PR / Issue 引用提示",
        "輸入框 PR / Issue 引用提示",
    );
    let refs_row = setting_row(
        refs_title,
        Some(
            locale
                .tr(
                    "Show @pr, @issue, @ci, and # quick-reference suggestions above the chat composer.",
                    "在对话输入框上方显示 @pr、@issue、@ci 与 # 快捷引用提示。",
                    "在對話輸入框上方顯示 @pr、@issue、@ci 與 # 快捷引用提示。",
                )
                .to_string(),
        ),
        toggle_switch(composer_refs, false, theme, move || {
            b_refs.send(SettingsCommand::SetRepoHubComposerReferences(
                !composer_refs,
            ));
        }),
        stacked,
        is_highlighted(signals, refs_title),
        theme,
    );

    let git_card = wb.repo_hub_git_branch_card;
    let b_git_card = bridge;
    let git_card_title = locale.tr(
        "Git branch PR status card",
        "Git 面板分支 PR 状态卡片",
        "Git 面板分支 PR 狀態卡片",
    );
    let git_card_row = setting_row(
        git_card_title,
        Some(
            locale
                .tr(
                    "Fetch and display the active branch's pull-request status inside the Git panel.",
                    "在右侧 Git 面板中自动查询并显示当前分支的 PR 状态卡片。",
                    "在右側 Git 面板中自動查詢並顯示目前分支的 PR 狀態卡片。",
                )
                .to_string(),
        ),
        toggle_switch(git_card, false, theme, move || {
            b_git_card.send(SettingsCommand::SetRepoHubGitBranchCard(!git_card));
        }),
        stacked,
        is_highlighted(signals, git_card_title),
        theme,
    );

    let integration_card = settings_card(
        Some(locale.tr("Workbench integrations", "工作台联动", "工作台連動")),
        None,
        None,
        vec![refs_row, git_card_row],
        theme,
    );

    view()
        .flex_col()
        .w_full()
        .gap(px(20.0))
        .child(entry_card)
        .child(integration_card)
        .into_element()
}
