//! Localized Settings Search catalog, bidirectional matcher, and keyboard
//! selection wrapping for the NSH Settings surface.

use vibex_desktop_model::DeveloperUiState;

use crate::bridge::{SettingsLocale, SettingsSection};

pub const SETTINGS_SEARCH_MAX_RESULTS: usize = 32;

/// Feature-flag visibility controlling which optional settings entries appear
/// in Settings Search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SettingsSearchVisibility {
    pub im_channels: bool,
    pub workflows: bool,
}

impl SettingsSearchVisibility {
    pub const fn all() -> Self {
        Self {
            im_channels: true,
            workflows: true,
        }
    }

    pub const fn from_developer(dev: &DeveloperUiState) -> Self {
        Self {
            im_channels: dev.im_channels_beta,
            workflows: dev.workflows_beta,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsSearchCandidate {
    pub section: SettingsSection,
    pub title: &'static str,
    pub description: &'static str,
    pub keywords: &'static [&'static str],
}

/// Builds the full localized search catalog across all settings sections,
/// omitting beta-gated entries when their flags are off.
pub fn settings_search_candidates(
    locale: SettingsLocale,
    im_channels_visible: bool,
) -> Vec<SettingsSearchCandidate> {
    settings_search_candidates_with_visibility(
        locale,
        SettingsSearchVisibility {
            im_channels: im_channels_visible,
            workflows: im_channels_visible,
        },
    )
}

/// Builds the localized search catalog filtered by per-feature beta visibility.
pub fn settings_search_candidates_with_visibility(
    locale: SettingsLocale,
    visibility: SettingsSearchVisibility,
) -> Vec<SettingsSearchCandidate> {
    let t =
        |en: &'static str, zh_cn: &'static str, zh_tw: &'static str| locale.tr(en, zh_cn, zh_tw);

    let mut out = vec![
        // General
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("Language", "语言", "語言"),
            description: t("Interface display language", "界面显示语言", "介面顯示語言"),
            keywords: &["language", "locale", "语言", "語言", "i18n"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("When closing the window", "关闭窗口时", "關閉視窗時"),
            description: t(
                "Keep running in system tray or quit Vibex",
                "保留在系统托盘后台运行或退出 Vibex",
                "保留在系統匣背景執行或結束 Vibex",
            ),
            keywords: &["close", "tray", "quit", "vibex", "托盘", "关闭", "退出"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("On startup", "启动时", "啟動時"),
            description: t(
                "Restore previous workspace or start a new session",
                "恢复上次工作区或打开新会话",
                "還原上次工作區或開啟新工作階段",
            ),
            keywords: &["startup", "restore", "launch", "启动", "恢复"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("Launch at login", "开机自动启动", "登入時自動啟動"),
            description: t(
                "Start Vibex automatically when you sign in",
                "登录系统时自动启动 Vibex",
                "登入系統時自動啟動 Vibex",
            ),
            keywords: &["autostart", "login", "boot", "开机", "自启"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("Setup guide", "新手引导", "設定指南"),
            description: t(
                "Reopen the NSH or GPUI onboarding walkthrough",
                "重新打开 NSH 版或 GPUI 版初始化引导",
                "重新開啟 NSH 版或 GPUI 版引導流程",
            ),
            keywords: &[
                "onboarding",
                "setup",
                "guide",
                "nsh",
                "gpui",
                "引导",
                "向导",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("Network proxy", "网络代理", "網路代理"),
            description: t(
                "Configure outbound HTTP/SOCKS proxy and bypass list",
                "配置出站 HTTP/SOCKS 代理与绕过列表",
                "設定出站 HTTP/SOCKS 代理與繞過清單",
            ),
            keywords: &[
                "proxy", "network", "http", "socks", "bypass", "代理", "网络",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t(
                "Agent User-Agent",
                "Agent 请求头 (User-Agent)",
                "Agent 請求標頭 (User-Agent)",
            ),
            description: t(
                "Forward each Agent CLI's native User-Agent header or use Vibex's gateway User-Agent",
                "选择透传各个 Agent CLI 原生 User-Agent 请求头或使用 Vibex 网关请求头",
                "選擇透傳各個 Agent CLI 原生 User-Agent 請求標頭或使用 Vibex 閘道請求標頭",
            ),
            keywords: &[
                "user-agent",
                "ua",
                "header",
                "gateway",
                "agent",
                "cli",
                "pass-through",
                "请求头",
                "透传",
                "原生",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t("System notifications", "系统通知", "系統通知"),
            description: t(
                "Master switch for desktop notifications",
                "桌面系统通知总开关",
                "桌面系統通知總開關",
            ),
            keywords: &["notifications", "alert", "通知", "提醒"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::General,
            title: t(
                "Vibex TUI local clients",
                "Vibex TUI 本地客户端",
                "Vibex TUI 本地用戶端",
            ),
            description: t(
                "Allow local Vibex TUI clients on this machine to attach",
                "允许本机 Vibex TUI 客户端连接",
                "允許本機 Vibex TUI 用戶端連線",
            ),
            keywords: &["tui", "cli", "local", "listener", "终端客户端", "本地连接"],
        },
        // Appearance
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Color scheme", "配色模式", "配色模式"),
            description: t(
                "System, Light, or Dark appearance",
                "跟随系统、浅色或深色外观",
                "跟隨系統、淺色或深色外觀",
            ),
            keywords: &[
                "theme", "dark", "light", "system", "外观", "深色", "浅色", "主题",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Themes", "主题配色", "主題配色"),
            description: t(
                "Choose paired light and dark palettes",
                "选择配对的浅色与深色主题",
                "選擇配對的淺色與深色主題",
            ),
            keywords: &["palette", "theme", "color", "主题", "配色"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Background image", "背景图片", "背景圖片"),
            description: t(
                "Wallpaper image, fit mode, veil dim level, and Gaussian blur",
                "自定义背景壁纸、填充方式、遮罩浓度与高斯模糊",
                "自訂背景桌布、填滿方式、遮罩濃度與高斯模糊",
            ),
            keywords: &[
                "wallpaper",
                "background",
                "image",
                "veil",
                "dim",
                "blur",
                "frosted",
                "壁纸",
                "背景",
                "模糊",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Window scale", "窗口缩放", "視窗縮放"),
            description: t(
                "Scale the entire desktop interface",
                "缩放整个桌面界面比例",
                "縮放整個桌面介面比例",
            ),
            keywords: &["zoom", "scale", "dpi", "缩放", "比例"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Reduced motion", "减弱动态效果", "減少動態效果"),
            description: t(
                "Minimize UI animations and transitions",
                "减少界面动画与过渡效果",
                "減少介面動畫與過場效果",
            ),
            keywords: &["motion", "animation", "accessibility", "动画", "无障碍"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Home arena", "首页竞技场", "首頁競技場"),
            description: t(
                "Show ambient arena scene on new-session home",
                "在新建会话首页显示竞技场场景",
                "在新增會話首頁顯示競技場場景",
            ),
            keywords: &["arena", "home", "boss", "首页", "竞技场"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t(
                "Pause animation when inactive",
                "窗口失焦时暂停动画",
                "視窗非使用中時暫停動畫",
            ),
            description: t(
                "Save power while window is in background",
                "窗口处于后台时暂停动画以节能",
                "視窗於背景時暫停動畫以節能",
            ),
            keywords: &["pause", "inactive", "power", "battery", "后台", "节能"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("High contrast", "高对比度", "高對比度"),
            description: t(
                "Increase visual contrast across surfaces",
                "增强界面色彩对比度",
                "增強介面色彩對比度",
            ),
            keywords: &["contrast", "accessibility", "对比度"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Interface font", "界面字体", "介面字型"),
            description: t(
                "UI font family, size, and weight",
                "界面字体族、字号与字重",
                "介面字型、字級與字重",
            ),
            keywords: &["font", "ui", "typeface", "size", "weight", "字体", "字号"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Code font", "代码字体", "程式碼字型"),
            description: t(
                "Monospace font for editor, diffs, and terminal",
                "编辑器、Diff 与终端使用的等宽字体",
                "編輯器、Diff 與終端機使用的等寬字型",
            ),
            keywords: &[
                "font",
                "code",
                "mono",
                "monospace",
                "terminal",
                "代码字体",
                "等宽",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Terminal ligatures", "终端连字", "終端機連字"),
            description: t(
                "Enable programming ligatures in terminal",
                "在终端中启用编程连字",
                "在終端機中啟用程式連字",
            ),
            keywords: &["ligatures", "font", "terminal", "连字"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Appearance,
            title: t("Terminal opacity", "终端不透明度", "終端機不透明度"),
            description: t(
                "Let wallpaper show through terminal background",
                "让背景透过终端表面显示",
                "讓背景透過終端機表面顯示",
            ),
            keywords: &["opacity", "transparent", "terminal", "透明度"],
        },
        // Shortcuts
        SettingsSearchCandidate {
            section: SettingsSection::Shortcuts,
            title: t("Toggle sidebar", "切换侧栏", "切換側邊欄"),
            description: t(
                "Keyboard shortcut to show or hide sidebar",
                "显示或隐藏侧边栏的快捷键",
                "顯示或隱藏側邊欄的快捷鍵",
            ),
            keywords: &["shortcut", "sidebar", "keybind", "快捷键", "侧栏"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Shortcuts,
            title: t(
                "Toggle conversation / terminal",
                "切换对话/终端模式",
                "切換對話/終端機模式",
            ),
            description: t(
                "Switch composer between Agent conversation and terminal",
                "在对话与终端输入模式间切换",
                "在對話與終端機輸入模式間切換",
            ),
            keywords: &[
                "shortcut",
                "composer",
                "terminal",
                "输入模式",
                "切换模式",
                "快捷键",
            ],
        },
        // Layout
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Workspace visual style",
                "主工作区视觉层次",
                "主工作區視覺層次",
            ),
            description: t(
                "Switch between floating rounded sheets and tiled panes",
                "切换悬浮圆角纸张或平铺分栏空间层次",
                "切換懸浮圓角紙張或平鋪分欄空間層次",
            ),
            keywords: &[
                "layout", "surface", "tiled", "floating", "card", "布局", "纸张", "悬浮", "平铺",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Frosted glass backdrop",
                "侧栏与底板毛玻璃效果",
                "側欄與底板毛玻璃效果",
            ),
            description: t(
                "Continuous translucent frosted glass across navigation and window backdrop",
                "使左侧导航区、顶栏与悬浮面板底层背景呈现连续毛玻璃效果",
                "使左側導覽區、頂欄與懸浮面板底層背景呈現連續毛玻璃效果",
            ),
            keywords: &[
                "frosted",
                "glass",
                "acrylic",
                "vibrancy",
                "blur",
                "毛玻璃",
                "磨砂玻璃",
                "通透",
                "亚克力",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t("Frosted tint opacity", "毛玻璃底色浓度", "毛玻璃底色濃度"),
            description: t(
                "Adjust backdrop tint coverage and translucency",
                "调节毛玻璃底层着色比例与通透度",
                "調節毛玻璃底層著色比例與通透度",
            ),
            keywords: &[
                "frosted",
                "opacity",
                "alpha",
                "transparency",
                "毛玻璃",
                "不透明度",
                "浓度",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t("Left navigation layout", "左侧导航架构", "左側導覽架構"),
            description: t(
                "Classic list, side icon bar, or compact top dock",
                "经典列表、侧翼图标栏或紧凑顶部坞",
                "經典清單、側翼圖示欄或緊湊頂部塢",
            ),
            keywords: &[
                "sidebar",
                "rail",
                "compact",
                "dock",
                "classic",
                "侧边栏",
                "导航",
                "紧凑",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Projects & Bots switcher order",
                "项目与 Bots 切换顺序",
                "專案與 Bots 切換順序",
            ),
            description: t(
                "Specify whether Projects or Bots leads the switcher and opens by default",
                "指定启用 Bot 后项目与 Bots 切换栏的先后次序及默认视图",
                "指定啟用 Bot 後專案與 Bots 切換列的先後次序及預設視圖",
            ),
            keywords: &[
                "sidebar", "projects", "bots", "tab", "order", "switcher", "项目", "切换", "顺序",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t("Multi-instance view", "多实例视图", "多實例視圖"),
            description: t(
                "Horizontal instance tabs or grouped instance sections",
                "横向实例标签栏或按实例分组树",
                "橫向實例分頁列或依實例分組樹",
            ),
            keywords: &[
                "instance",
                "multi",
                "grouped",
                "tabs",
                "hosts",
                "多实例",
                "分组",
                "标签栏",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Edge-hover quick peek",
                "折叠状态下边缘悬停速览",
                "摺疊狀態下邊緣懸停速覽",
            ),
            description: t(
                "Open a temporary floating directory drawer on pointer hover while collapsed",
                "左侧栏折叠后指针移至展开按钮或侧翼图标栏时弹出浮动预览面板",
                "左側欄摺疊後指標移至展開按鈕或側翼圖示列時彈出浮動預覽面板",
            ),
            keywords: &["hover", "peek", "float", "sidebar", "悬停", "速览"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Sync directory scroll to focused session",
                "切换焦点会话时同步定位目录",
                "切換焦點工作階段時同步定位目錄",
            ),
            description: t(
                "Expand parent folders and scroll the active session into view",
                "激活不同会话时自动展开所属项目并滚动定位至对应条目",
                "啟用不同工作階段時自動展開所屬專案並捲動定位至對應項目",
            ),
            keywords: &["follow", "locate", "reveal", "session", "同步", "定位"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t("Sidebar hierarchy", "侧栏层级样式", "側邊欄層級樣式"),
            description: t(
                "Session view or Workspace view with Git worktree rows",
                "会话视图或带 Git Worktree 层级的工作区视图",
                "會話視圖或帶 Git Worktree 層級的工作區視圖",
            ),
            keywords: &[
                "sidebar",
                "hierarchy",
                "compact",
                "detailed",
                "侧栏",
                "层级",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Show Git change count",
                "显示 Git 变更计数",
                "顯示 Git 變更計數",
            ),
            description: t(
                "Display uncommitted file counts alongside projects and Git triggers",
                "在项目条目与 Git 入口旁标注未提交改动文件数量",
                "於專案項目與 Git 入口旁標註未提交變更檔案數量",
            ),
            keywords: &["git", "diff", "badge", "sidebar", "变更"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Global navigation entries & order",
                "全局功能入口与顺序",
                "全域功能入口與順序",
            ),
            description: if visibility.workflows {
                t(
                    "Show, hide, or reorder Config Center, Usage, Repo Hub, and Workflows",
                    "开启、隐藏或调整配置中心、用量统计、仓库中心与工作流的顺序",
                    "開啟、隱藏或調整設定中心、用量統計、倉庫中心與工作流的順序",
                )
            } else {
                t(
                    "Show, hide, or reorder Config Center, Usage, and Repo Hub",
                    "开启、隐藏或调整配置中心、用量统计与仓库中心的顺序",
                    "開啟、隱藏或調整設定中心、用量統計與倉庫中心的順序",
                )
            },
            keywords: &[
                "sidebar",
                "navigation",
                "order",
                "repo",
                "hub",
                "usage",
                "入口",
                "排序",
                "仓库中心",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Right workbench & integrated panel",
                "右侧工作台与集成面板",
                "右側工作台與整合面板",
            ),
            description: t(
                "Docked right icon rail or integrated multi-tab workbench panel with pinned file tree",
                "固定右侧图标栏或一体化多标签集成面板（支持并排固定文件树）",
                "固定右側圖示欄或一體化多分頁整合面板（支援並排固定檔案樹）",
            ),
            keywords: &[
                "right",
                "rail",
                "integrated",
                "panel",
                "launcher",
                "pin",
                "右侧栏",
                "集成面板",
                "文件树",
                "启动台",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Bottom terminal span",
                "底部终端停靠跨度",
                "底部終端機停靠跨度",
            ),
            description: t(
                "Span bottom terminal across the full workspace or only under the conversation",
                "设置底部终端面板横跨主工作区或仅停靠于对话列下方",
                "設定底部終端機面板橫跨主工作區或僅停靠於對話欄下方",
            ),
            keywords: &["terminal", "bottom", "span", "dock", "底部终端", "停靠"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t(
                "Session content width",
                "会话内容阅读宽度",
                "工作階段內容閱讀寬度",
            ),
            description: t(
                "Narrow, Standard, or Full conversation reading column",
                "窄幅、标准或全宽对话阅读版心",
                "窄幅、標準或全寬對話閱讀版心",
            ),
            keywords: &["width", "layout", "column", "宽度", "会话"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Layout,
            title: t("Turn preview rail", "轮次预览导轨", "輪次預覽導軌"),
            description: t(
                "Display a compact turn index along the conversation edge",
                "在对话侧边展示轮次快速跳转索引导轨",
                "於對話側邊顯示輪次快速跳轉索引導軌",
            ),
            keywords: &["rail", "preview", "turns", "timeline", "导轨"],
        },
        // Shortcuts
        SettingsSearchCandidate {
            section: SettingsSection::Shortcuts,
            title: t("Keyboard shortcuts", "键盘快捷键", "鍵盤快捷鍵"),
            description: t(
                "Customize or reset all workbench shortcuts",
                "自定义或重置所有工作台快捷键",
                "自訂或重設所有工作台快捷鍵",
            ),
            keywords: &[
                "shortcuts",
                "keybindings",
                "hotkeys",
                "keys",
                "快捷键",
                "按键",
            ],
        },
        // Workbench
        SettingsSearchCandidate {
            section: SettingsSection::Workbench,
            title: t(
                "Default new-session location",
                "新建会话默认位置",
                "新增工作階段預設位置",
            ),
            description: t(
                "Current checkout or isolated Git worktree",
                "当前工作目录或新建 Git Worktree",
                "目前工作目錄或新增 Git Worktree",
            ),
            keywords: &["worktree", "checkout", "session", "location", "工作树"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Workbench,
            title: t("Editor window", "编辑器窗口模式", "編輯器視窗模式"),
            description: t(
                "Open preview/editor inline or in a separate window",
                "内联打开或独立窗口打开编辑器",
                "內嵌開啟或獨立視窗開啟編輯器",
            ),
            keywords: &["editor", "preview", "window", "inline", "编辑器"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Workbench,
            title: t("Editor tabs", "编辑器标签页展示", "編輯器分頁顯示"),
            description: t(
                "Single scrollable row or multi-row stacked tabs",
                "单行横向滚动或多行堆叠展示标签页",
                "單行橫向捲動或多行堆疊顯示分頁",
            ),
            keywords: &[
                "editor",
                "tabs",
                "tab",
                "wrap",
                "stacked",
                "multi-row",
                "single-row",
                "标签",
                "标签页",
                "多行",
                "堆叠",
                "单行",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Workbench,
            title: t(
                "Workspace state scope",
                "工作区状态作用域",
                "工作區狀態作用範圍",
            ),
            description: t(
                "Track editor tabs per project, session, or group",
                "按项目、会话或会话组保存编辑器状态",
                "依專案、工作階段或群組保存編輯器狀態",
            ),
            keywords: &["workspace", "scope", "tabs", "layout", "工作区"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Workbench,
            title: t("Editor autosave", "编辑器自动保存", "編輯器自動儲存"),
            description: t(
                "Manual, After delay, or On focus change",
                "手动保存、延迟自动保存或失焦自动保存",
                "手動儲存、延遲自動儲存或失焦自動儲存",
            ),
            keywords: &["autosave", "save", "delay", "editor", "自动保存"],
        },
        // Session
        SettingsSearchCandidate {
            section: SettingsSection::Session,
            title: t("Reasoning display", "思考过程显示", "思考過程顯示"),
            description: t(
                "Placement, default expansion, and streaming window",
                "思考块展示位置、默认展开与流式窗口",
                "思考區塊位置、預設展開與串流視窗",
            ),
            keywords: &["reasoning", "thinking", "thought", "思考", "推理"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Session,
            title: t(
                "Auto-collapse tool calls",
                "自动折叠工具调用",
                "自動摺疊工具呼叫",
            ),
            description: t(
                "Fold completed tool call runs into summary rows",
                "将连续工具调用折叠为单行摘要",
                "將連續工具呼叫摺疊為單行摘要",
            ),
            keywords: &[
                "collapse",
                "tools",
                "fold",
                "tool calls",
                "折叠",
                "工具调用",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Session,
            title: t("Session extensions", "会话扩展能力", "工作階段擴充功能"),
            description: t(
                "Reactions, auto title, input prediction, Intelligent UI, inline code tint, file hover preview",
                "表情回应、自动标题、输入预测、智能 UI、行内代码高亮与文件悬停预览",
                "表情回應、自動標題、輸入預測、智慧 UI、行內程式碼高亮與檔案懸停預覽",
            ),
            keywords: &[
                "reactions",
                "title",
                "predict",
                "intelligent ui",
                "inline code",
                "highlight",
                "file preview",
                "hover",
                "智能",
                "行内代码",
                "高亮",
                "悬停预览",
                "扩展",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Session,
            title: t("Composer send key", "消息发送快捷键", "訊息傳送快捷鍵"),
            description: t(
                "Queue sending mode and Enter vs Cmd/Ctrl+Enter",
                "排队发送模式及回车发送键",
                "佇列傳送模式與 Enter 傳送鍵",
            ),
            keywords: &["composer", "send", "enter", "queue", "发送", "排队"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Session,
            title: t("Auto-continue", "自动继续", "自動繼續"),
            description: t(
                "Default auto-continue behavior across projects",
                "全局默认自动继续及覆盖清理",
                "全域預設自動繼續與覆蓋清理",
            ),
            keywords: &["auto-continue", "continue", "自动继续"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Session,
            title: t("Agent notifications", "Agent 事件通知", "Agent 事件通知"),
            description: t(
                "Notify on completed, needs input, or failed turns",
                "在完成、等待输入或出错时通知",
                "於完成、等待輸入或出錯時通知",
            ),
            keywords: &[
                "notifications",
                "completed",
                "failed",
                "input",
                "通知",
                "需要输入",
                "失败",
            ],
        },
        // Archived
        SettingsSearchCandidate {
            section: SettingsSection::Archived,
            title: t("Archived sessions", "已归档会话", "已封存工作階段"),
            description: t(
                "Auto-archive policy, browse, restore, or delete",
                "自动归档策略、浏览、恢复与永久删除",
                "自動封存策略、瀏覽、還原與永久刪除",
            ),
            keywords: &[
                "archive",
                "archived",
                "restore",
                "auto-archive",
                "归档",
                "恢复",
            ],
        },
        // Helper AI
        SettingsSearchCandidate {
            section: SettingsSection::HelperAi,
            title: t("Helper AI", "辅助 AI", "輔助 AI"),
            description: t(
                "Model source, run options, and connection test",
                "模型来源、运行参数与连通性测试",
                "模型來源、執行參數與連線測試",
            ),
            keywords: &[
                "helper", "ai", "utility", "gateway", "provider", "辅助", "模型",
            ],
        },
        // Terminal
        SettingsSearchCandidate {
            section: SettingsSection::Terminal,
            title: t(
                "Terminal shell & behavior",
                "终端 Shell 与行为",
                "終端機 Shell 與行為",
            ),
            description: t(
                "Open location, default shell, and working directory",
                "打开位置、默认 Shell 与工作目录",
                "開啟位置、預設 Shell 與工作目錄",
            ),
            keywords: &["terminal", "shell", "zsh", "bash", "powershell", "终端"],
        },
        // Browser
        SettingsSearchCandidate {
            section: SettingsSection::Browser,
            title: t("Open web links in", "网页链接打开方式", "網頁連結開啟方式"),
            description: t(
                "Open web links in the embedded browser or local default app",
                "切换使用内置浏览器或本地默认应用打开网页地址",
                "切換使用內建瀏覽器或本機預設應用開啟網頁網址",
            ),
            keywords: &[
                "browser",
                "link",
                "url",
                "web",
                "open",
                "external",
                "default app",
                "system",
                "内置浏览器",
                "默认应用",
                "网页",
                "网址",
                "地址",
                "链接",
                "外部浏览器",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Browser,
            title: t("Start page", "起始页", "起始頁"),
            description: t(
                "Default page opened for new browser tabs",
                "新建浏览器标签页的默认地址",
                "新增瀏覽器分頁的預設網址",
            ),
            keywords: &["browser", "start page", "homepage", "起始页", "浏览器"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Browser,
            title: t("Search engine", "搜索引擎", "搜尋引擎"),
            description: t(
                "Engine used when searching from the address bar",
                "浏览器地址栏使用的搜索引擎",
                "瀏覽器網址列使用的搜尋引擎",
            ),
            keywords: &[
                "browser",
                "search engine",
                "google",
                "bing",
                "搜索引擎",
                "浏览器",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Browser,
            title: t(
                "Browser login state & data",
                "浏览器登录态与数据",
                "瀏覽器登入狀態與資料",
            ),
            description: t(
                "Import cookies/profiles, lossless frames, downloads, clear data",
                "导入本地浏览器登录态、无损画面、下载与清理数据",
                "匯入本地瀏覽器登入狀態、無損畫面、下載與清理資料",
            ),
            keywords: &[
                "cookies",
                "import",
                "downloads",
                "lossless",
                "clear",
                "登录态",
                "导入",
            ],
        },
        // Computer
        SettingsSearchCandidate {
            section: SettingsSection::Computer,
            title: t("Computer use", "电脑操作", "電腦操作"),
            description: t(
                "Desktop driver, virtual desktop, panel, approval, Wayland",
                "桌面驱动、虚拟桌面、监控面板、审批策略与 Wayland",
                "桌面驅動、虛擬桌面、監控面板、審批策略與 Wayland",
            ),
            keywords: &[
                "computer",
                "driver",
                "wayland",
                "approval",
                "virtual desktop",
                "电脑操作",
                "驱动",
            ],
        },
        // Phone
        SettingsSearchCandidate {
            section: SettingsSection::Phone,
            title: t("Paired phones", "已配对手机", "已配對手機"),
            description: t(
                "Paired mobile devices and per-device phone control switches",
                "已配对手机设备列表与单台设备的手机控制开关",
                "已配對手機裝置清單與單台裝置的手機控制開關",
            ),
            keywords: &[
                "phone",
                "phone control",
                "paired",
                "mobile",
                "device",
                "android",
                "手机",
                "手机控制",
                "配对",
                "设备",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Phone,
            title: t("Phone live preview", "手机实时预览", "手機即時預覽"),
            description: t(
                "Live preview toggle, Relay route policy, and resolution",
                "实时画面开关、中继路由与预览分辨率",
                "即時畫面開關、中繼路由與預覽解析度",
            ),
            keywords: &[
                "phone",
                "phone control",
                "mobile",
                "preview",
                "relay",
                "bandwidth",
                "手机",
                "手机控制",
                "预览",
            ],
        },
        // Speech
        SettingsSearchCandidate {
            section: SettingsSection::Speech,
            title: t("Speech input", "语音输入", "語音輸入"),
            description: t(
                "Voice-to-text source, local Whisper, provider STT, and language",
                "语音转文字引擎、本机 Whisper、服务商 STT 与识别语言",
                "語音轉文字引擎、本機 Whisper、服務商 STT 與辨識語言",
            ),
            keywords: &[
                "speech",
                "voice",
                "stt",
                "whisper",
                "microphone",
                "dictation",
                "live",
                "语音",
                "语音输入",
                "转写",
                "麦克风",
            ],
        },
        // Compute workers
        SettingsSearchCandidate {
            section: SettingsSection::ComputeWorkers,
            title: t("Compute workers", "计算节点", "運算節點"),
            description: t(
                "Paired workers, agent access, jobs and wipe receipts",
                "已配对节点、Agent 使用权限、任务与清除回执",
                "已配對節點、Agent 使用權限、任務與清除回執",
            ),
            keywords: &[
                "compute",
                "worker",
                "remote exec",
                "job",
                "build",
                "wipe",
                "receipt",
                "计算",
                "节点",
            ],
        },
        // Connections
        SettingsSearchCandidate {
            section: SettingsSection::Connections,
            title: t("Remote instances", "远端实例", "遠端實例"),
            description: t(
                "Manage SSH, WSL, and paired remote runtimes",
                "管理 SSH、WSL 与配对的远端运行时",
                "管理 SSH、WSL 與配對的遠端執行階段",
            ),
            keywords: &[
                "ssh",
                "wsl",
                "remote",
                "connections",
                "pair",
                "bootstrap",
                "远端",
                "连接",
            ],
        },
        // External control (Operator Access)
        SettingsSearchCandidate {
            section: SettingsSection::OperatorAccess,
            title: t("External control", "外部控制", "外部控制"),
            description: t(
                "External MCP/HTTP listener, access tokens, scopes, audit",
                "外部 MCP/HTTP 监听、访问令牌、权限矩阵与审计日志",
                "外部 MCP/HTTP 監聽、存取權杖、權限矩陣與稽核日誌",
            ),
            keywords: &[
                "external",
                "control",
                "operator",
                "token",
                "mcp",
                "listener",
                "api",
                "audit",
                "外部控制",
                "令牌",
                "运维",
            ],
        },
        // Data
        SettingsSearchCandidate {
            section: SettingsSection::Data,
            title: t("Storage & data cleanup", "存储与数据清理", "儲存與資料清理"),
            description: t(
                "Inspect disk usage, clear sessions/terminals/diagnostics",
                "查看磁盘占用、清理会话/终端/诊断数据与导入 RC",
                "查看磁碟佔用、清理工作階段/終端機/診斷資料與匯入 RC",
            ),
            keywords: &[
                "storage",
                "data",
                "disk",
                "cleanup",
                "diagnostics",
                "usage",
                "存储",
                "清理",
                "诊断",
            ],
        },
        // Developer
        SettingsSearchCandidate {
            section: SettingsSection::Developer,
            title: t("FPS monitor", "帧率监控 (FPS)", "影格率監控 (FPS)"),
            description: t(
                "Show real-time frame rate overlay on the workbench",
                "在工作台界面叠加显示实时帧率",
                "在工作台介面疊加顯示即時幀率",
            ),
            keywords: &["fps", "performance", "developer", "hud", "帧率", "开发者"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Developer,
            title: t("Experimental features", "实验性功能", "實驗性功能"),
            description: t(
                "IM channels (beta) and Workflows (beta) switches",
                "消息渠道（Beta）与工作流（Beta）开关",
                "訊息管道（Beta）與工作流（Beta）開關",
            ),
            keywords: &[
                "beta",
                "experimental",
                "im",
                "channels",
                "workflow",
                "workflows",
                "工作流",
                "實驗",
                "实验",
                "开发者",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::Developer,
            title: t("Workflows (Beta)", "工作流（Beta）", "工作流（Beta）"),
            description: t(
                "Enable multi-agent visual workflows across desktop, mobile, and TUI",
                "启用多 Agent 可视化工作流，在桌面端、移动端与终端显示入口",
                "啟用多 Agent 視覺化工作流，在桌面端、行動端與終端顯示入口",
            ),
            keywords: &[
                "workflow",
                "workflows",
                "automation",
                "flowchart",
                "pipeline",
                "beta",
                "experimental",
                "developer",
                "工作流",
                "自动化",
                "實驗",
                "实验",
                "开发者",
            ],
        },
        // About
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Software update", "软件更新", "軟體更新"),
            description: t(
                "Check for updates, release notes, and update channel",
                "检查更新、查看发行说明与更新通道",
                "檢查更新、查看發行說明與更新通道",
            ),
            keywords: &[
                "update",
                "version",
                "release notes",
                "nightly",
                "stable",
                "更新",
                "版本",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Automatic updates", "自动更新", "自動更新"),
            description: t(
                "Check for new Vibex versions in the background",
                "在后台自动检查 Vibex 新版本",
                "在背景自動檢查 Vibex 新版本",
            ),
            keywords: &["update", "auto", "automatic", "自动更新", "更新"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Update prompts", "更新提示", "更新提示"),
            description: t(
                "Show a notification when a new release is ready",
                "发现新版本时在工作台内提示更新",
                "發現新版本時在工作台內提示更新",
            ),
            keywords: &["update", "prompt", "notify", "更新提示", "提醒"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t(
                "What's new after updates",
                "更新后显示新功能提示",
                "更新後顯示新功能提示",
            ),
            description: t(
                "Show a concise highlight summary on first launch after stable updates",
                "在稳定版更新后首次打开时展示精简新功能亮点与提示",
                "在穩定版更新後首次開啟時顯示精簡新功能亮點與提示",
            ),
            keywords: &[
                "whats new",
                "what's new",
                "highlights",
                "changelog",
                "新功能",
                "更新亮点",
                "更新提示",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("What's new", "更新亮点", "更新亮點"),
            description: t(
                "Review bundled feature highlights and tips for recent releases",
                "回顾近期版本的内置新功能亮点与提示",
                "回顧近期版本的內建新功能亮點與提示",
            ),
            keywords: &[
                "whats new",
                "what's new",
                "highlights",
                "release notes",
                "新功能",
                "更新亮点",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Agent updates", "Agent 更新", "Agent 更新"),
            description: t(
                "Check, notify, and automatically update Vibex-managed Agents",
                "检查、通知并自动更新 Vibex 托管安装的 Agent",
                "檢查、通知並自動更新 Vibex 託管安裝的 Agent",
            ),
            keywords: &[
                "agent",
                "update",
                "managed",
                "acp",
                "auto update",
                "更新",
                "托管",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Agent automatic updates", "自动更新策略", "自動更新策略"),
            description: t(
                "Choose notify-only, verified releases, or latest releases for idle managed Agents",
                "设置空闲托管 Agent 的自动更新策略：仅通知、已验证版本或最新版",
                "設定閒置託管 Agent 的自動更新策略：僅通知、已驗證版本或最新版",
            ),
            keywords: &[
                "agent",
                "auto update",
                "verified",
                "latest",
                "自动更新",
                "策略",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Issues & feedback", "问题与反馈", "問題與意見回饋"),
            description: t(
                "Report bugs or request features on GitHub",
                "在 GitHub 上报告问题或提出建议",
                "在 GitHub 上回報問題或提出建議",
            ),
            keywords: &[
                "issues",
                "feedback",
                "bug",
                "report",
                "feature",
                "github",
                "反馈",
                "问题",
                "报告问题",
                "功能建议",
            ],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("Contact us", "联系我们", "聯絡我們"),
            description: t(
                "Reach Vibex community discussions, website, and docs",
                "访问 Vibex 社区讨论、官网与文档",
                "造訪 Vibex 社群討論、官網與文件",
            ),
            keywords: &["contact", "discussions", "support", "docs", "联系", "社区"],
        },
        SettingsSearchCandidate {
            section: SettingsSection::About,
            title: t("About & feedback", "关于与反馈", "關於與回饋"),
            description: t(
                "Version info, environment summary, issues, and license",
                "版本信息、环境摘要、问题反馈与开源协议",
                "版本資訊、環境摘要、問題回饋與開源授權",
            ),
            keywords: &[
                "about", "feedback", "issues", "license", "github", "关于", "反馈",
            ],
        },
    ];

    out.push(SettingsSearchCandidate {
        section: SettingsSection::Bot,
        title: t("Enable Bot", "启用 Bot", "啟用 Bot"),
        description: t(
            "Enable or disable Bot workspace mode and sidebar switcher",
            "开启或关闭 Bot 工作区模式与侧栏切换入口",
            "開啟或關閉 Bot 工作區模式與側邊欄切換入口",
        ),
        keywords: &[
            "bot",
            "enable",
            "disable",
            "toggle",
            "启用",
            "关闭",
            "工作区",
        ],
    });
    out.push(SettingsSearchCandidate {
        section: SettingsSection::Bot,
        title: t(
            "Show Bot-created worktrees",
            "显示 Bot 创建的 Worktree",
            "顯示 Bot 建立的 Worktree",
        ),
        description: t(
            "Show Git worktrees created by Bots in the Projects sidebar",
            "在项目侧栏中显示 Bot 创建的 Git Worktree",
            "在專案側邊欄中顯示 Bot 建立的 Git Worktree",
        ),
        keywords: &["bot", "worktree", "sidebar", "workspace", "工作区"],
    });
    out.push(SettingsSearchCandidate {
        section: SettingsSection::Bot,
        title: t(
            "Show Bot unread badge",
            "显示 Bot 未读角标",
            "顯示 Bot 未讀角標",
        ),
        description: t(
            "Show unread message counts on the Bots sidebar tab",
            "在侧栏 Bots 切换标签上显示未读消息角标",
            "在側邊欄 Bots 切換分頁上顯示未讀訊息角標",
        ),
        keywords: &["bot", "unread", "badge", "sidebar", "未读", "角标"],
    });
    out.push(SettingsSearchCandidate {
        section: SettingsSection::Bot,
        title: t(
            "Bot inspector width",
            "Bot 详情面板宽度",
            "Bot 詳情面板寬度",
        ),
        description: t(
            "Default width of the Bot inspector drawer",
            "设置 Bot 右侧详情面板的默认宽度",
            "設定 Bot 右側詳情面板的預設寬度",
        ),
        keywords: &["bot", "inspector", "drawer", "width", "详情", "宽度"],
    });

    out.push(SettingsSearchCandidate {
        section: SettingsSection::RepoHub,
        title: t(
            "Default Repo Hub tab",
            "仓库中心默认标签页",
            "倉庫中心預設分頁",
        ),
        description: t(
            "Choose the default tab when opening Repo Hub",
            "设置打开仓库中心时默认显示的标签页",
            "設定開啟倉庫中心時預設顯示的分頁",
        ),
        keywords: &[
            "repo",
            "hub",
            "forge",
            "tab",
            "pr",
            "issues",
            "ci",
            "仓库中心",
        ],
    });
    out.push(SettingsSearchCandidate {
        section: SettingsSection::RepoHub,
        title: t(
            "Composer PR / Issue references",
            "输入框 PR / Issue 引用提示",
            "輸入框 PR / Issue 引用提示",
        ),
        description: t(
            "Show @pr, @issue, and @ci suggestions in the chat composer",
            "在对话输入框中显示 @pr、@issue 与 @ci 引用提示",
            "在對話輸入框中顯示 @pr、@issue 與 @ci 引用提示",
        ),
        keywords: &[
            "repo",
            "hub",
            "forge",
            "pr",
            "issue",
            "composer",
            "仓库中心",
            "引用",
        ],
    });
    out.push(SettingsSearchCandidate {
        section: SettingsSection::RepoHub,
        title: t(
            "Git branch PR status card",
            "Git 面板分支 PR 状态卡片",
            "Git 面板分支 PR 狀態卡片",
        ),
        description: t(
            "Show active branch pull-request status in the Git panel",
            "在 Git 面板中显示当前分支的 PR 状态卡片",
            "在 Git 面板中顯示目前分支的 PR 狀態卡片",
        ),
        keywords: &[
            "repo",
            "hub",
            "forge",
            "git",
            "branch",
            "pr",
            "仓库中心",
            "分支",
        ],
    });

    if visibility.im_channels {
        out.push(SettingsSearchCandidate {
            section: SettingsSection::Channels,
            title: t("IM channels", "IM 渠道", "IM 頻道"),
            description: t(
                "Connect Telegram bots, pair identities, and bind sessions",
                "配置 Telegram 机器人、身份配对与会话绑定",
                "設定 Telegram 機器人、身分配對與工作階段綁定",
            ),
            keywords: &["im", "telegram", "channels", "bot", "pair", "渠道", "消息"],
        });
    }

    out
}

/// Filters the catalog by bidirectional case-insensitive substring matching,
/// capped at [`SETTINGS_SEARCH_MAX_RESULTS`].
pub fn search_candidates_for_query(
    query: &str,
    locale: SettingsLocale,
    im_channels_visible: bool,
) -> Vec<SettingsSearchCandidate> {
    search_candidates_for_query_with_visibility(
        query,
        locale,
        SettingsSearchVisibility {
            im_channels: im_channels_visible,
            workflows: im_channels_visible,
        },
    )
}

/// Filters the catalog using explicit per-feature beta visibility flags.
pub fn search_candidates_for_query_with_visibility(
    query: &str,
    locale: SettingsLocale,
    visibility: SettingsSearchVisibility,
) -> Vec<SettingsSearchCandidate> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<&str> = q.split_whitespace().collect();
    let en_candidates = if locale == SettingsLocale::En {
        None
    } else {
        Some(settings_search_candidates_with_visibility(
            SettingsLocale::En,
            visibility,
        ))
    };
    settings_search_candidates_with_visibility(locale, visibility)
        .into_iter()
        .enumerate()
        .filter(|(idx, c)| {
            let section_label = c.section.label(locale).to_lowercase();
            let title_l = c.title.to_lowercase();
            let desc_l = c.description.to_lowercase();
            let en_fallback = en_candidates
                .as_ref()
                .and_then(|list| list.get(*idx))
                .map(|en_c| {
                    (
                        en_c.section.label(SettingsLocale::En).to_lowercase(),
                        en_c.title.to_lowercase(),
                        en_c.description.to_lowercase(),
                    )
                });
            tokens.iter().all(|tok| {
                title_l.contains(tok)
                    || desc_l.contains(tok)
                    || section_label.contains(tok)
                    || c.keywords.iter().any(|kw| kw.to_lowercase().contains(tok))
                    || en_fallback.as_ref().is_some_and(|(sec, title, desc)| {
                        sec.contains(tok) || title.contains(tok) || desc.contains(tok)
                    })
            })
        })
        .map(|(_, c)| c)
        .take(SETTINGS_SEARCH_MAX_RESULTS)
        .collect()
}

/// Returns the highest-ranked section for a search query, if any.
pub fn section_for_query(
    query: &str,
    locale: SettingsLocale,
    im_channels_visible: bool,
) -> Option<SettingsSection> {
    search_candidates_for_query(query, locale, im_channels_visible)
        .first()
        .map(|c| c.section)
}

/// Returns the highest-ranked section for a search query with explicit beta visibility.
pub fn section_for_query_with_visibility(
    query: &str,
    locale: SettingsLocale,
    visibility: SettingsSearchVisibility,
) -> Option<SettingsSection> {
    search_candidates_for_query_with_visibility(query, locale, visibility)
        .first()
        .map(|c| c.section)
}

/// Wraps Up/Down keyboard navigation index across `len` search results.
pub fn wrap_search_selection(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    ((current as isize + delta).rem_euclid(len as isize)) as usize
}
