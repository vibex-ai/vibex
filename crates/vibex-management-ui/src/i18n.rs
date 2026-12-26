//! Localized labels and copy helpers for `vibex-management-ui`.
//!
//! Follows Vibex copy guidelines strictly:
//! - Zero trailing ellipses (`…` / `...`) on buttons, menu items, or dropdown
//!   trigger labels.
//! - Supports all 10 shipped languages through `NshLocale`.

use vibex_core::{
    McpServerScopeKind, McpServerStatus, McpServerTransportKind, PluginAutoUpdatePolicy,
    PluginCategory, PluginLifecycleState, PluginSourceKind, PluginTrustTier, PluginVisibility,
    PromptKind, PromptScopeKind, PromptStatus, ResourceAgentMatrixSourceKind,
    ResourceDiscoveryStatus, SkillScopeKind, SkillSourceKind, SkillStatus,
};
use vibex_nsh_ui::NshLocale;

pub fn config_center_title(locale: NshLocale) -> &'static str {
    locale.tr("Config Center", "配置中心", "設定中心")
}

pub fn nav_agents_label(_locale: NshLocale) -> &'static str {
    "Agents"
}

pub fn nav_providers_label(_locale: NshLocale) -> &'static str {
    "Provider"
}

pub fn nav_mcp_label(_locale: NshLocale) -> &'static str {
    "MCP"
}

pub fn nav_skills_label(_locale: NshLocale) -> &'static str {
    "Skills"
}

pub fn nav_prompts_label(_locale: NshLocale) -> &'static str {
    "Prompt"
}

pub fn nav_plugins_label(_locale: NshLocale) -> &'static str {
    "Plugins"
}

pub fn plugins_section_title(locale: NshLocale) -> &'static str {
    locale.tr("Plugins", "插件", "外掛")
}

pub fn plugin_category_label(category: PluginCategory, locale: NshLocale) -> &'static str {
    match category {
        PluginCategory::All => locale.tr("All", "全部", "全部"),
        PluginCategory::NativeUi => locale.tr("Native Panels", "原生面板", "原生面板"),
        PluginCategory::Theme => locale.tr("Themes", "主题皮肤", "主題外觀"),
        PluginCategory::McpBundle => locale.tr("MCP Bundles", "MCP 能力包", "MCP 能力包"),
        PluginCategory::BotExtension => locale.tr("Bot Extensions", "Bot 扩展", "Bot 擴充"),
        PluginCategory::Connector => locale.tr("Connectors", "连接器", "連接器"),
        PluginCategory::Development => locale.tr("Development", "开发工具", "開發工具"),
        PluginCategory::Data => locale.tr("Data", "数据处理", "資料處理"),
        PluginCategory::Productivity => locale.tr("Productivity", "效率增强", "效率增強"),
        PluginCategory::Other => locale.tr("Other", "其他", "其他"),
    }
}

pub fn plugin_trust_label(tier: PluginTrustTier, locale: NshLocale) -> &'static str {
    match tier {
        PluginTrustTier::Official => locale.tr("Official", "官方", "官方"),
        PluginTrustTier::Verified => locale.tr("Verified", "认证", "認證"),
        PluginTrustTier::Community => locale.tr("Community", "社区", "社群"),
        PluginTrustTier::LocalDev => locale.tr("Local dev", "本地开发", "本機開發"),
    }
}

pub fn plugin_source_label(source: PluginSourceKind, locale: NshLocale) -> &'static str {
    match source {
        PluginSourceKind::BuiltIn => locale.tr("Built-in", "内置", "內建"),
        PluginSourceKind::Marketplace => locale.tr("Marketplace", "市场安装", "市集安裝"),
        PluginSourceKind::GitRepository => locale.tr("Git Repo", "Git 仓库", "Git 儲存庫"),
        PluginSourceKind::LocalDirectory => locale.tr("Local dev", "本地目录", "本機資料夾"),
        PluginSourceKind::AiAuthored => locale.tr("Created with AI", "AI 创建", "AI 建立"),
    }
}

pub fn plugin_lifecycle_label(state: PluginLifecycleState, locale: NshLocale) -> &'static str {
    match state {
        PluginLifecycleState::Enabled => locale.tr("Enabled", "已启用", "已啟用"),
        PluginLifecycleState::Disabled => locale.tr("Disabled", "已停用", "已停用"),
        PluginLifecycleState::PendingApproval => locale.tr("Needs approval", "待授权", "待授權"),
        PluginLifecycleState::DisabledByAdvisory => {
            locale.tr("Blocked for safety", "已因安全通告停用", "已因安全通告停用")
        }
        PluginLifecycleState::Incompatible => locale.tr("Incompatible", "版本不兼容", "版本不相容"),
        PluginLifecycleState::Error => locale.tr("Error", "异常", "異常"),
    }
}

pub fn plugin_auto_update_label(policy: PluginAutoUpdatePolicy, locale: NshLocale) -> &'static str {
    match policy {
        PluginAutoUpdatePolicy::Default => locale.tr("Default", "默认策略", "預設策略"),
        PluginAutoUpdatePolicy::Auto => locale.tr("Auto-update", "自动更新", "自動更新"),
        PluginAutoUpdatePolicy::Manual => locale.tr("Manual only", "仅手动更新", "僅手動更新"),
    }
}

pub fn plugin_visibility_label(visibility: PluginVisibility, locale: NshLocale) -> &'static str {
    match visibility {
        PluginVisibility::Public => locale.tr("Public", "公开", "公開"),
        PluginVisibility::Private => locale.tr("Only me", "仅自己可见", "僅自己可見"),
        PluginVisibility::Unlisted => locale.tr("Unlisted", "已下架", "已下架"),
    }
}

pub fn mcp_scope_label(scope: McpServerScopeKind, locale: NshLocale) -> &'static str {
    match scope {
        McpServerScopeKind::Global => locale.tr("Global", "全局", "全域"),
        McpServerScopeKind::User => locale.tr("User", "用户", "使用者"),
        McpServerScopeKind::Workspace => locale.tr("Workspace", "工作区", "工作區"),
        McpServerScopeKind::Project => locale.tr("Project", "项目", "專案"),
    }
}

pub fn mcp_transport_label(transport: McpServerTransportKind) -> &'static str {
    match transport {
        McpServerTransportKind::Stdio => "stdio",
        McpServerTransportKind::Http => "HTTP",
        McpServerTransportKind::Sse => "SSE",
    }
}

/// Descriptive localized runtime mode shown in MCP detail header cards
/// (`Remote HTTP`, `Remote SSE`, `Local Stdio`).
pub fn mcp_runtime_mode_label(
    transport: McpServerTransportKind,
    locale: NshLocale,
) -> &'static str {
    match transport {
        McpServerTransportKind::Stdio => locale.tr("Local Stdio", "本地 Stdio", "本機 Stdio"),
        McpServerTransportKind::Http => locale.tr("Remote HTTP", "远程 HTTP", "遠端 HTTP"),
        McpServerTransportKind::Sse => locale.tr("Remote SSE", "远程 SSE", "遠端 SSE"),
    }
}

/// Localized display label for an MCP registry package / distribution kind.
pub fn mcp_package_kind_label(kind: &str, locale: NshLocale) -> Option<String> {
    let trimmed = kind.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.to_ascii_lowercase();
    let label = match normalized.as_str() {
        "remote" => locale.tr("Hosted", "远程托管", "遠端託管").to_string(),
        "npm" => "npm".to_string(),
        "pypi" => "PyPI".to_string(),
        "oci" => "OCI".to_string(),
        "mcpb" => "MCP Bundle".to_string(),
        _ => trimmed.to_string(),
    };
    Some(label)
}

pub fn mcp_status_label(status: McpServerStatus, locale: NshLocale) -> &'static str {
    match status {
        McpServerStatus::Enabled => locale.tr("Enabled", "已启用", "已啟用"),
        McpServerStatus::Disabled => locale.tr("Disabled", "已停用", "已停用"),
    }
}

pub fn skill_source_kind_label(kind: SkillSourceKind, locale: NshLocale) -> &'static str {
    match kind {
        SkillSourceKind::Manual => locale.tr("Manual", "手动创建", "手動建立"),
        SkillSourceKind::GitRepo => locale.tr("Git Repo", "Git 仓库", "Git 儲存庫"),
        SkillSourceKind::LocalFolder => locale.tr("Local Folder", "本地目录", "本地資料夾"),
        SkillSourceKind::Marketplace => locale.tr("Marketplace", "市场安装", "市集安裝"),
    }
}

pub fn skill_scope_label(scope: SkillScopeKind, locale: NshLocale) -> &'static str {
    match scope {
        SkillScopeKind::Global => locale.tr("Global", "全局", "全域"),
        SkillScopeKind::User => locale.tr("User", "用户", "使用者"),
        SkillScopeKind::Project => locale.tr("Project", "项目", "專案"),
        SkillScopeKind::Workspace => locale.tr("Workspace", "工作区", "工作區"),
    }
}

pub fn skill_status_label(status: SkillStatus, locale: NshLocale) -> &'static str {
    match status {
        SkillStatus::Enabled => locale.tr("Enabled", "已启用", "已啟用"),
        SkillStatus::Disabled => locale.tr("Disabled", "已停用", "已停用"),
    }
}

pub fn prompt_kind_label(kind: PromptKind, locale: NshLocale) -> &'static str {
    match kind {
        PromptKind::ReusablePrompt => {
            locale.tr("Reusable Prompt", "可复用提示词", "可重複使用提示詞")
        }
        PromptKind::SlashCommand => locale.tr("Slash Command", "斜杠命令", "斜線指令"),
        PromptKind::SystemSnippet => locale.tr("System Snippet", "系统片段", "系統片段"),
    }
}

pub fn prompt_scope_label(scope: PromptScopeKind, locale: NshLocale) -> &'static str {
    match scope {
        PromptScopeKind::Global => locale.tr("Global", "全局", "全域"),
        PromptScopeKind::User => locale.tr("User", "用户", "使用者"),
        PromptScopeKind::Project => locale.tr("Project", "项目", "專案"),
        PromptScopeKind::Workspace => locale.tr("Workspace", "工作区", "工作區"),
    }
}

pub fn prompt_status_label(status: PromptStatus, locale: NshLocale) -> &'static str {
    match status {
        PromptStatus::Enabled => locale.tr("Enabled", "已启用", "已啟用"),
        PromptStatus::Disabled => locale.tr("Disabled", "已停用", "已停用"),
        PromptStatus::Archived => locale.tr("Archived", "已归档", "已封存"),
    }
}

pub fn matrix_source_label(
    source: ResourceAgentMatrixSourceKind,
    locale: NshLocale,
) -> &'static str {
    match source {
        ResourceAgentMatrixSourceKind::Manual => locale.tr("Manual", "手动", "手動"),
        ResourceAgentMatrixSourceKind::NativeImport => locale.tr("Imported", "导入", "匯入"),
        ResourceAgentMatrixSourceKind::LegacyBackfill => locale.tr("Migrated", "迁移", "遷移"),
    }
}

pub fn discovery_status_label(status: ResourceDiscoveryStatus, locale: NshLocale) -> &'static str {
    match status {
        ResourceDiscoveryStatus::Importable => locale.tr("Importable", "可导入", "可匯入"),
        ResourceDiscoveryStatus::AlreadyImported => {
            locale.tr("Already Imported", "已导入", "已匯入")
        }
        ResourceDiscoveryStatus::Unsupported => locale.tr("Unsupported", "不支持", "不支援"),
        ResourceDiscoveryStatus::Error => locale.tr("Error", "错误", "錯誤"),
    }
}
