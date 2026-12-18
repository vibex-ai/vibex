//! Localized labels and copy helpers for `vibex-management-ui`.
//!
//! Follows Vibex copy guidelines strictly:
//! - Zero trailing ellipses (`…` / `...`) on buttons, menu items, or dropdown
//!   trigger labels.
//! - Supports all 10 shipped languages through `NshLocale`.

use vibex_core::{
    McpServerScopeKind, McpServerStatus, McpServerTransportKind, PromptKind, PromptScopeKind,
    PromptStatus, ResourceAgentMatrixSourceKind, ResourceDiscoveryStatus, SkillScopeKind,
    SkillSourceKind, SkillStatus,
};
use vibex_nsh_ui::NshLocale;

pub fn config_center_title(locale: NshLocale) -> &'static str {
    locale.tr("Config Center", "配置中心", "設定中心")
}

pub fn nav_agents_label(locale: NshLocale) -> &'static str {
    locale.tr("Agents", "Agents", "Agents")
}

pub fn nav_providers_label(locale: NshLocale) -> &'static str {
    locale.tr("Providers", "供应商", "供應商")
}

pub fn nav_mcp_label(_locale: NshLocale) -> &'static str {
    "MCP"
}

pub fn nav_skills_label(_locale: NshLocale) -> &'static str {
    "Skills"
}

pub fn nav_prompts_label(locale: NshLocale) -> &'static str {
    locale.tr("Prompts", "提示词", "提示詞")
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
