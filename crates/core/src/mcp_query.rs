//! Query planning and CJK-to-ASCII expansion for the official MCP registry.
//!
//! The official MCP registry (`registry.modelcontextprotocol.io/v0.1/servers`)
//! performs substring search exclusively against `server.name`, whose schema
//! enforces ASCII reverse-DNS identifiers (`^[a-zA-Z0-9.-]+/[a-zA-Z0-9._-]+$`)
//! and rejects queries shorter than three characters with HTTP 422.
//!
//! When a user searches in Chinese (including two-character brand or tool names
//! such as `飞书` or `微信`), this module expands the query into up to three
//! curated English / pinyin registry keywords and records an explicit
//! [`McpMarketSearchNotice`] so clients can tell the user how the search was
//! interpreted instead of silently falling back to the default catalog page.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::market::{McpMarketEntry, McpMarketSearchNotice, McpMarketTransportFilter};

/// Shortest query the official MCP registry's `search` parameter accepts.
pub const MCP_REGISTRY_MIN_QUERY_CHARS: usize = 3;

/// Longest query forwarded or expanded before trimming.
pub const MCP_REGISTRY_MAX_QUERY_CHARS: usize = 120;

/// Maximum number of expanded ASCII terms queried upstream for a single
/// non-ASCII user search.
pub const MCP_REGISTRY_MAX_EXPANDED_QUERIES: usize = 3;

/// Execution plan derived from one user MCP market query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpQueryPlan {
    /// Original trimmed query (bounded to `MCP_REGISTRY_MAX_QUERY_CHARS`).
    pub original: String,
    /// Upstream ASCII `search=` terms to query. Empty means either browse mode
    /// (`!is_search`) or an unmappable non-ASCII query (`is_search`).
    pub upstream_queries: Vec<String>,
    /// Secondary terms used only to boost/rank merged results without widening
    /// the upstream fan-out.
    pub boost_terms: Vec<String>,
    /// Advisory notice surfaced back to clients.
    pub notice: Option<McpMarketSearchNotice>,
    /// `true` when the request represents an actual search rather than browse.
    pub is_search: bool,
    /// `true` when `upstream_queries` were derived by expanding/translating a
    /// non-ASCII query rather than forwarding the user's text verbatim.
    pub rewritten: bool,
}

impl McpQueryPlan {
    /// Effective rewritten ASCII terms to disclose in the response metadata.
    pub fn effective_queries(&self) -> Vec<String> {
        if self.rewritten {
            self.upstream_queries.clone()
        } else {
            Vec::new()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AliasKind {
    /// Specific product, platform, or vendor name (e.g. `飞书`, `小红书`, `高德`).
    /// Brand matches take precedence as upstream queries so compound queries
    /// like `飞书文档` search Feishu/Lark instead of flooding with generic `docs`.
    Brand,
    /// Generic capability or domain category (e.g. `数据库`, `天气`, `浏览器`).
    Category,
}

struct AliasEntry {
    pattern: &'static str,
    kind: AliasKind,
    terms: &'static [&'static str],
}

/// Curated Simplified & Traditional Chinese → ASCII MCP registry keywords.
///
/// Entries are matched longest-pattern-first against the lowercased query, so
/// compound phrases (`企业微信`, `高德地图`, `思源笔记`) take priority over
/// their substrings (`微信`, `地图`, `笔记`).
const CHINESE_ALIASES: &[AliasEntry] = &[
    // --- Chinese platforms, apps & ecosystems (Brands) ---
    AliasEntry {
        pattern: "飞书",
        kind: AliasKind::Brand,
        terms: &["feishu", "lark"],
    },
    AliasEntry {
        pattern: "飛書",
        kind: AliasKind::Brand,
        terms: &["feishu", "lark"],
    },
    AliasEntry {
        pattern: "企业微信",
        kind: AliasKind::Brand,
        terms: &["wecom", "wechat"],
    },
    AliasEntry {
        pattern: "企業微信",
        kind: AliasKind::Brand,
        terms: &["wecom", "wechat"],
    },
    AliasEntry {
        pattern: "企微",
        kind: AliasKind::Brand,
        terms: &["wecom", "wechat"],
    },
    AliasEntry {
        pattern: "微信公众号",
        kind: AliasKind::Brand,
        terms: &["wechat", "weixin"],
    },
    AliasEntry {
        pattern: "微信",
        kind: AliasKind::Brand,
        terms: &["wechat", "weixin"],
    },
    AliasEntry {
        pattern: "钉钉",
        kind: AliasKind::Brand,
        terms: &["dingtalk", "ding"],
    },
    AliasEntry {
        pattern: "釘釘",
        kind: AliasKind::Brand,
        terms: &["dingtalk", "ding"],
    },
    AliasEntry {
        pattern: "小红书",
        kind: AliasKind::Brand,
        terms: &["xiaohongshu", "rednote"],
    },
    AliasEntry {
        pattern: "小紅書",
        kind: AliasKind::Brand,
        terms: &["xiaohongshu", "rednote"],
    },
    AliasEntry {
        pattern: "高德",
        kind: AliasKind::Brand,
        terms: &["amap"],
    },
    AliasEntry {
        pattern: "百度",
        kind: AliasKind::Brand,
        terms: &["baidu"],
    },
    AliasEntry {
        pattern: "腾讯云",
        kind: AliasKind::Brand,
        terms: &["tencent"],
    },
    AliasEntry {
        pattern: "騰訊雲",
        kind: AliasKind::Brand,
        terms: &["tencent"],
    },
    AliasEntry {
        pattern: "腾讯",
        kind: AliasKind::Brand,
        terms: &["tencent"],
    },
    AliasEntry {
        pattern: "騰訊",
        kind: AliasKind::Brand,
        terms: &["tencent"],
    },
    AliasEntry {
        pattern: "阿里云",
        kind: AliasKind::Brand,
        terms: &["aliyun", "alibaba"],
    },
    AliasEntry {
        pattern: "阿里雲",
        kind: AliasKind::Brand,
        terms: &["aliyun", "alibaba"],
    },
    AliasEntry {
        pattern: "阿里巴巴",
        kind: AliasKind::Brand,
        terms: &["alibaba", "aliyun"],
    },
    AliasEntry {
        pattern: "阿里",
        kind: AliasKind::Brand,
        terms: &["aliyun", "alibaba"],
    },
    AliasEntry {
        pattern: "华为云",
        kind: AliasKind::Brand,
        terms: &["huawei"],
    },
    AliasEntry {
        pattern: "華為雲",
        kind: AliasKind::Brand,
        terms: &["huawei"],
    },
    AliasEntry {
        pattern: "华为",
        kind: AliasKind::Brand,
        terms: &["huawei"],
    },
    AliasEntry {
        pattern: "華為",
        kind: AliasKind::Brand,
        terms: &["huawei"],
    },
    AliasEntry {
        pattern: "字节跳动",
        kind: AliasKind::Brand,
        terms: &["bytedance", "volcengine"],
    },
    AliasEntry {
        pattern: "字節跳動",
        kind: AliasKind::Brand,
        terms: &["bytedance", "volcengine"],
    },
    AliasEntry {
        pattern: "火山引擎",
        kind: AliasKind::Brand,
        terms: &["volcengine", "bytedance"],
    },
    AliasEntry {
        pattern: "字节",
        kind: AliasKind::Brand,
        terms: &["bytedance", "volcengine"],
    },
    AliasEntry {
        pattern: "抖音",
        kind: AliasKind::Brand,
        terms: &["douyin", "tiktok"],
    },
    AliasEntry {
        pattern: "哔哩哔哩",
        kind: AliasKind::Brand,
        terms: &["bilibili"],
    },
    AliasEntry {
        pattern: "嗶哩嗶哩",
        kind: AliasKind::Brand,
        terms: &["bilibili"],
    },
    AliasEntry {
        pattern: "b站",
        kind: AliasKind::Brand,
        terms: &["bilibili"],
    },
    AliasEntry {
        pattern: "淘宝",
        kind: AliasKind::Brand,
        terms: &["taobao"],
    },
    AliasEntry {
        pattern: "淘寶",
        kind: AliasKind::Brand,
        terms: &["taobao"],
    },
    AliasEntry {
        pattern: "京东",
        kind: AliasKind::Brand,
        terms: &["jingdong"],
    },
    AliasEntry {
        pattern: "京東",
        kind: AliasKind::Brand,
        terms: &["jingdong"],
    },
    AliasEntry {
        pattern: "美团",
        kind: AliasKind::Brand,
        terms: &["meituan"],
    },
    AliasEntry {
        pattern: "美團",
        kind: AliasKind::Brand,
        terms: &["meituan"],
    },
    AliasEntry {
        pattern: "知乎",
        kind: AliasKind::Brand,
        terms: &["zhihu"],
    },
    AliasEntry {
        pattern: "微博",
        kind: AliasKind::Brand,
        terms: &["weibo"],
    },
    AliasEntry {
        pattern: "豆瓣",
        kind: AliasKind::Brand,
        terms: &["douban"],
    },
    AliasEntry {
        pattern: "语雀",
        kind: AliasKind::Brand,
        terms: &["yuque"],
    },
    AliasEntry {
        pattern: "語雀",
        kind: AliasKind::Brand,
        terms: &["yuque"],
    },
    AliasEntry {
        pattern: "思源",
        kind: AliasKind::Brand,
        terms: &["siyuan"],
    },
    AliasEntry {
        pattern: "滴答",
        kind: AliasKind::Brand,
        terms: &["ticktick", "dida"],
    },
    AliasEntry {
        pattern: "有道",
        kind: AliasKind::Brand,
        terms: &["youdao"],
    },
    AliasEntry {
        pattern: "网易云",
        kind: AliasKind::Brand,
        terms: &["netease"],
    },
    AliasEntry {
        pattern: "网易",
        kind: AliasKind::Brand,
        terms: &["netease"],
    },
    AliasEntry {
        pattern: "網易",
        kind: AliasKind::Brand,
        terms: &["netease"],
    },
    AliasEntry {
        pattern: "金山",
        kind: AliasKind::Brand,
        terms: &["wps", "kingsoft"],
    },
    AliasEntry {
        pattern: "携程",
        kind: AliasKind::Brand,
        terms: &["ctrip", "trip"],
    },
    AliasEntry {
        pattern: "攜程",
        kind: AliasKind::Brand,
        terms: &["ctrip", "trip"],
    },
    AliasEntry {
        pattern: "火车票",
        kind: AliasKind::Brand,
        terms: &["12306", "train"],
    },
    AliasEntry {
        pattern: "火車票",
        kind: AliasKind::Brand,
        terms: &["12306", "train"],
    },
    AliasEntry {
        pattern: "高铁",
        kind: AliasKind::Brand,
        terms: &["12306", "train"],
    },
    AliasEntry {
        pattern: "高鐵",
        kind: AliasKind::Brand,
        terms: &["12306", "train"],
    },
    AliasEntry {
        pattern: "铁路",
        kind: AliasKind::Brand,
        terms: &["12306", "train"],
    },
    AliasEntry {
        pattern: "智谱",
        kind: AliasKind::Brand,
        terms: &["zhipu", "glm"],
    },
    AliasEntry {
        pattern: "智譜",
        kind: AliasKind::Brand,
        terms: &["zhipu", "glm"],
    },
    AliasEntry {
        pattern: "通义千问",
        kind: AliasKind::Brand,
        terms: &["qwen", "dashscope"],
    },
    AliasEntry {
        pattern: "通义",
        kind: AliasKind::Brand,
        terms: &["qwen", "dashscope"],
    },
    AliasEntry {
        pattern: "通義",
        kind: AliasKind::Brand,
        terms: &["qwen", "dashscope"],
    },
    AliasEntry {
        pattern: "千问",
        kind: AliasKind::Brand,
        terms: &["qwen", "dashscope"],
    },
    AliasEntry {
        pattern: "豆包",
        kind: AliasKind::Brand,
        terms: &["doubao", "volcengine"],
    },
    AliasEntry {
        pattern: "深度求索",
        kind: AliasKind::Brand,
        terms: &["deepseek"],
    },
    AliasEntry {
        pattern: "月之暗面",
        kind: AliasKind::Brand,
        terms: &["kimi", "moonshot"],
    },
    AliasEntry {
        pattern: "稀土掘金",
        kind: AliasKind::Brand,
        terms: &["juejin"],
    },
    AliasEntry {
        pattern: "掘金",
        kind: AliasKind::Brand,
        terms: &["juejin"],
    },
    AliasEntry {
        pattern: "码云",
        kind: AliasKind::Brand,
        terms: &["gitee"],
    },
    AliasEntry {
        pattern: "碼雲",
        kind: AliasKind::Brand,
        terms: &["gitee"],
    },
    AliasEntry {
        pattern: "禅道",
        kind: AliasKind::Brand,
        terms: &["zentao", "chandao"],
    },
    AliasEntry {
        pattern: "禪道",
        kind: AliasKind::Brand,
        terms: &["zentao", "chandao"],
    },
    AliasEntry {
        pattern: "群晖",
        kind: AliasKind::Brand,
        terms: &["synology", "qunhui"],
    },
    AliasEntry {
        pattern: "群暉",
        kind: AliasKind::Brand,
        terms: &["synology", "qunhui"],
    },
    AliasEntry {
        pattern: "谷歌",
        kind: AliasKind::Brand,
        terms: &["google"],
    },
    AliasEntry {
        pattern: "微软",
        kind: AliasKind::Brand,
        terms: &["microsoft", "azure"],
    },
    AliasEntry {
        pattern: "微軟",
        kind: AliasKind::Brand,
        terms: &["microsoft", "azure"],
    },
    AliasEntry {
        pattern: "苹果",
        kind: AliasKind::Brand,
        terms: &["apple"],
    },
    AliasEntry {
        pattern: "蘋果",
        kind: AliasKind::Brand,
        terms: &["apple"],
    },
    AliasEntry {
        pattern: "亚马逊",
        kind: AliasKind::Brand,
        terms: &["aws", "amazon"],
    },
    AliasEntry {
        pattern: "亞馬遜",
        kind: AliasKind::Brand,
        terms: &["aws", "amazon"],
    },
    AliasEntry {
        pattern: "推特",
        kind: AliasKind::Brand,
        terms: &["twitter"],
    },
    AliasEntry {
        pattern: "油管",
        kind: AliasKind::Brand,
        terms: &["youtube"],
    },
    AliasEntry {
        pattern: "电报",
        kind: AliasKind::Brand,
        terms: &["telegram"],
    },
    AliasEntry {
        pattern: "電報",
        kind: AliasKind::Brand,
        terms: &["telegram"],
    },
    AliasEntry {
        pattern: "油猴",
        kind: AliasKind::Brand,
        terms: &["browser"],
    },
    AliasEntry {
        pattern: "天眼查",
        kind: AliasKind::Brand,
        terms: &["tianyancha"],
    },
    AliasEntry {
        pattern: "企查查",
        kind: AliasKind::Brand,
        terms: &["qichacha"],
    },
    AliasEntry {
        pattern: "墨刀",
        kind: AliasKind::Brand,
        terms: &["modao"],
    },
    AliasEntry {
        pattern: "蓝湖",
        kind: AliasKind::Brand,
        terms: &["lanhu"],
    },
    AliasEntry {
        pattern: "扣子",
        kind: AliasKind::Brand,
        terms: &["coze", "kouzi"],
    },
    AliasEntry {
        pattern: "魔搭",
        kind: AliasKind::Brand,
        terms: &["modelscope", "moda"],
    },
    AliasEntry {
        pattern: "讯飞",
        kind: AliasKind::Brand,
        terms: &["xunfei", "iflytek"],
    },
    AliasEntry {
        pattern: "訊飛",
        kind: AliasKind::Brand,
        terms: &["xunfei", "iflytek"],
    },
    // --- Common capability, developer & productivity categories ---
    AliasEntry {
        pattern: "文件系统",
        kind: AliasKind::Category,
        terms: &["filesystem"],
    },
    AliasEntry {
        pattern: "檔案系統",
        kind: AliasKind::Category,
        terms: &["filesystem"],
    },
    AliasEntry {
        pattern: "本地文件",
        kind: AliasKind::Category,
        terms: &["filesystem", "file"],
    },
    AliasEntry {
        pattern: "数据库",
        kind: AliasKind::Category,
        terms: &["database", "postgres", "mysql"],
    },
    AliasEntry {
        pattern: "數據庫",
        kind: AliasKind::Category,
        terms: &["database", "postgres", "mysql"],
    },
    AliasEntry {
        pattern: "資料庫",
        kind: AliasKind::Category,
        terms: &["database", "postgres", "mysql"],
    },
    AliasEntry {
        pattern: "多维表格",
        kind: AliasKind::Category,
        terms: &["bitable", "airtable", "sheets"],
    },
    AliasEntry {
        pattern: "多維表格",
        kind: AliasKind::Category,
        terms: &["bitable", "airtable", "sheets"],
    },
    AliasEntry {
        pattern: "电子表格",
        kind: AliasKind::Category,
        terms: &["sheets", "excel", "spreadsheet"],
    },
    AliasEntry {
        pattern: "表格",
        kind: AliasKind::Category,
        terms: &["sheets", "excel", "airtable"],
    },
    AliasEntry {
        pattern: "文档",
        kind: AliasKind::Category,
        terms: &["docs", "document", "markdown"],
    },
    AliasEntry {
        pattern: "文檔",
        kind: AliasKind::Category,
        terms: &["docs", "document", "markdown"],
    },
    AliasEntry {
        pattern: "文件",
        kind: AliasKind::Category,
        terms: &["filesystem", "file"],
    },
    AliasEntry {
        pattern: "檔案",
        kind: AliasKind::Category,
        terms: &["filesystem", "file"],
    },
    AliasEntry {
        pattern: "知识库",
        kind: AliasKind::Category,
        terms: &["wiki", "knowledge", "notion"],
    },
    AliasEntry {
        pattern: "知識庫",
        kind: AliasKind::Category,
        terms: &["wiki", "knowledge", "notion"],
    },
    AliasEntry {
        pattern: "笔记",
        kind: AliasKind::Category,
        terms: &["notes", "notion", "obsidian"],
    },
    AliasEntry {
        pattern: "筆記",
        kind: AliasKind::Category,
        terms: &["notes", "notion", "obsidian"],
    },
    AliasEntry {
        pattern: "网页搜索",
        kind: AliasKind::Category,
        terms: &["search", "brave", "tavily"],
    },
    AliasEntry {
        pattern: "搜索",
        kind: AliasKind::Category,
        terms: &["search", "brave", "tavily"],
    },
    AliasEntry {
        pattern: "搜尋",
        kind: AliasKind::Category,
        terms: &["search", "brave", "tavily"],
    },
    AliasEntry {
        pattern: "浏览器",
        kind: AliasKind::Category,
        terms: &["browser", "playwright", "puppeteer"],
    },
    AliasEntry {
        pattern: "瀏覽器",
        kind: AliasKind::Category,
        terms: &["browser", "playwright", "puppeteer"],
    },
    AliasEntry {
        pattern: "爬虫",
        kind: AliasKind::Category,
        terms: &["crawl", "firecrawl", "scrape"],
    },
    AliasEntry {
        pattern: "爬蟲",
        kind: AliasKind::Category,
        terms: &["crawl", "firecrawl", "scrape"],
    },
    AliasEntry {
        pattern: "抓取",
        kind: AliasKind::Category,
        terms: &["fetch", "firecrawl", "scrape"],
    },
    AliasEntry {
        pattern: "网页",
        kind: AliasKind::Category,
        terms: &["web", "fetch", "browser"],
    },
    AliasEntry {
        pattern: "網頁",
        kind: AliasKind::Category,
        terms: &["web", "fetch", "browser"],
    },
    AliasEntry {
        pattern: "电子邮箱",
        kind: AliasKind::Category,
        terms: &["email", "mail", "gmail"],
    },
    AliasEntry {
        pattern: "邮箱",
        kind: AliasKind::Category,
        terms: &["email", "mail", "gmail"],
    },
    AliasEntry {
        pattern: "郵箱",
        kind: AliasKind::Category,
        terms: &["email", "mail", "gmail"],
    },
    AliasEntry {
        pattern: "邮件",
        kind: AliasKind::Category,
        terms: &["email", "mail", "gmail"],
    },
    AliasEntry {
        pattern: "郵件",
        kind: AliasKind::Category,
        terms: &["email", "mail", "gmail"],
    },
    AliasEntry {
        pattern: "日历",
        kind: AliasKind::Category,
        terms: &["calendar"],
    },
    AliasEntry {
        pattern: "日曆",
        kind: AliasKind::Category,
        terms: &["calendar"],
    },
    AliasEntry {
        pattern: "日程",
        kind: AliasKind::Category,
        terms: &["calendar", "schedule"],
    },
    AliasEntry {
        pattern: "行事曆",
        kind: AliasKind::Category,
        terms: &["calendar"],
    },
    AliasEntry {
        pattern: "待办",
        kind: AliasKind::Category,
        terms: &["todo", "task", "ticktick"],
    },
    AliasEntry {
        pattern: "待辦",
        kind: AliasKind::Category,
        terms: &["todo", "task", "ticktick"],
    },
    AliasEntry {
        pattern: "任务",
        kind: AliasKind::Category,
        terms: &["task", "linear", "jira"],
    },
    AliasEntry {
        pattern: "任務",
        kind: AliasKind::Category,
        terms: &["task", "linear", "jira"],
    },
    AliasEntry {
        pattern: "清单",
        kind: AliasKind::Category,
        terms: &["todo", "list", "ticktick"],
    },
    AliasEntry {
        pattern: "清單",
        kind: AliasKind::Category,
        terms: &["todo", "list", "ticktick"],
    },
    AliasEntry {
        pattern: "地图",
        kind: AliasKind::Category,
        terms: &["maps", "amap", "geo"],
    },
    AliasEntry {
        pattern: "地圖",
        kind: AliasKind::Category,
        terms: &["maps", "amap", "geo"],
    },
    AliasEntry {
        pattern: "导航",
        kind: AliasKind::Category,
        terms: &["maps", "amap", "navigation"],
    },
    AliasEntry {
        pattern: "導航",
        kind: AliasKind::Category,
        terms: &["maps", "amap", "navigation"],
    },
    AliasEntry {
        pattern: "位置",
        kind: AliasKind::Category,
        terms: &["location", "maps", "geo"],
    },
    AliasEntry {
        pattern: "天气",
        kind: AliasKind::Category,
        terms: &["weather"],
    },
    AliasEntry {
        pattern: "天氣",
        kind: AliasKind::Category,
        terms: &["weather"],
    },
    AliasEntry {
        pattern: "气象",
        kind: AliasKind::Category,
        terms: &["weather"],
    },
    AliasEntry {
        pattern: "翻译",
        kind: AliasKind::Category,
        terms: &["translate"],
    },
    AliasEntry {
        pattern: "翻譯",
        kind: AliasKind::Category,
        terms: &["translate"],
    },
    AliasEntry {
        pattern: "思维导图",
        kind: AliasKind::Category,
        terms: &["mindmap", "mermaid", "diagram"],
    },
    AliasEntry {
        pattern: "流程图",
        kind: AliasKind::Category,
        terms: &["mermaid", "diagram", "flowchart"],
    },
    AliasEntry {
        pattern: "架构图",
        kind: AliasKind::Category,
        terms: &["diagram", "mermaid"],
    },
    AliasEntry {
        pattern: "图表",
        kind: AliasKind::Category,
        terms: &["chart", "mermaid", "diagram"],
    },
    AliasEntry {
        pattern: "圖表",
        kind: AliasKind::Category,
        terms: &["chart", "mermaid", "diagram"],
    },
    AliasEntry {
        pattern: "图片",
        kind: AliasKind::Category,
        terms: &["image", "vision"],
    },
    AliasEntry {
        pattern: "圖片",
        kind: AliasKind::Category,
        terms: &["image", "vision"],
    },
    AliasEntry {
        pattern: "图像",
        kind: AliasKind::Category,
        terms: &["image", "vision"],
    },
    AliasEntry {
        pattern: "生图",
        kind: AliasKind::Category,
        terms: &["image", "flux", "draw"],
    },
    AliasEntry {
        pattern: "绘图",
        kind: AliasKind::Category,
        terms: &["draw", "image", "diagram"],
    },
    AliasEntry {
        pattern: "设计",
        kind: AliasKind::Category,
        terms: &["figma", "design"],
    },
    AliasEntry {
        pattern: "設計",
        kind: AliasKind::Category,
        terms: &["figma", "design"],
    },
    AliasEntry {
        pattern: "视频",
        kind: AliasKind::Category,
        terms: &["video", "youtube"],
    },
    AliasEntry {
        pattern: "視頻",
        kind: AliasKind::Category,
        terms: &["video", "youtube"],
    },
    AliasEntry {
        pattern: "影片",
        kind: AliasKind::Category,
        terms: &["video", "youtube"],
    },
    AliasEntry {
        pattern: "音频",
        kind: AliasKind::Category,
        terms: &["audio", "speech", "voice"],
    },
    AliasEntry {
        pattern: "音頻",
        kind: AliasKind::Category,
        terms: &["audio", "speech", "voice"],
    },
    AliasEntry {
        pattern: "语音",
        kind: AliasKind::Category,
        terms: &["voice", "speech", "audio"],
    },
    AliasEntry {
        pattern: "語音",
        kind: AliasKind::Category,
        terms: &["voice", "speech", "audio"],
    },
    AliasEntry {
        pattern: "音乐",
        kind: AliasKind::Category,
        terms: &["music", "spotify"],
    },
    AliasEntry {
        pattern: "音樂",
        kind: AliasKind::Category,
        terms: &["music", "spotify"],
    },
    AliasEntry {
        pattern: "股票",
        kind: AliasKind::Category,
        terms: &["stock", "finance", "yahoo"],
    },
    AliasEntry {
        pattern: "行情",
        kind: AliasKind::Category,
        terms: &["stock", "market", "finance"],
    },
    AliasEntry {
        pattern: "金融",
        kind: AliasKind::Category,
        terms: &["finance", "stock"],
    },
    AliasEntry {
        pattern: "财经",
        kind: AliasKind::Category,
        terms: &["finance", "stock", "news"],
    },
    AliasEntry {
        pattern: "財經",
        kind: AliasKind::Category,
        terms: &["finance", "stock", "news"],
    },
    AliasEntry {
        pattern: "财报",
        kind: AliasKind::Category,
        terms: &["finance", "sec", "stock"],
    },
    AliasEntry {
        pattern: "加密货币",
        kind: AliasKind::Category,
        terms: &["crypto", "blockchain"],
    },
    AliasEntry {
        pattern: "区块链",
        kind: AliasKind::Category,
        terms: &["blockchain", "crypto", "web3"],
    },
    AliasEntry {
        pattern: "區塊鏈",
        kind: AliasKind::Category,
        terms: &["blockchain", "crypto", "web3"],
    },
    AliasEntry {
        pattern: "新闻",
        kind: AliasKind::Category,
        terms: &["news", "rss"],
    },
    AliasEntry {
        pattern: "新聞",
        kind: AliasKind::Category,
        terms: &["news", "rss"],
    },
    AliasEntry {
        pattern: "资讯",
        kind: AliasKind::Category,
        terms: &["news", "rss"],
    },
    AliasEntry {
        pattern: "資訊",
        kind: AliasKind::Category,
        terms: &["news", "rss"],
    },
    AliasEntry {
        pattern: "热搜",
        kind: AliasKind::Category,
        terms: &["news", "trend", "hot"],
    },
    AliasEntry {
        pattern: "代码",
        kind: AliasKind::Category,
        terms: &["github", "git", "code"],
    },
    AliasEntry {
        pattern: "代碼",
        kind: AliasKind::Category,
        terms: &["github", "git", "code"],
    },
    AliasEntry {
        pattern: "仓库",
        kind: AliasKind::Category,
        terms: &["github", "gitlab", "git"],
    },
    AliasEntry {
        pattern: "倉庫",
        kind: AliasKind::Category,
        terms: &["github", "gitlab", "git"],
    },
    AliasEntry {
        pattern: "命令行",
        kind: AliasKind::Category,
        terms: &["terminal", "shell"],
    },
    AliasEntry {
        pattern: "终端",
        kind: AliasKind::Category,
        terms: &["terminal", "shell"],
    },
    AliasEntry {
        pattern: "終端",
        kind: AliasKind::Category,
        terms: &["terminal", "shell"],
    },
    AliasEntry {
        pattern: "容器",
        kind: AliasKind::Category,
        terms: &["docker", "kubernetes"],
    },
    AliasEntry {
        pattern: "云服务",
        kind: AliasKind::Category,
        terms: &["cloud", "aws", "cloudflare"],
    },
    AliasEntry {
        pattern: "云计算",
        kind: AliasKind::Category,
        terms: &["cloud", "aws", "cloudflare"],
    },
    AliasEntry {
        pattern: "监控",
        kind: AliasKind::Category,
        terms: &["grafana", "sentry", "datadog"],
    },
    AliasEntry {
        pattern: "監控",
        kind: AliasKind::Category,
        terms: &["grafana", "sentry", "datadog"],
    },
    AliasEntry {
        pattern: "日志",
        kind: AliasKind::Category,
        terms: &["log", "grafana", "sentry"],
    },
    AliasEntry {
        pattern: "日誌",
        kind: AliasKind::Category,
        terms: &["log", "grafana", "sentry"],
    },
    AliasEntry {
        pattern: "告警",
        kind: AliasKind::Category,
        terms: &["alert", "pagerduty", "grafana"],
    },
    AliasEntry {
        pattern: "记忆",
        kind: AliasKind::Category,
        terms: &["memory"],
    },
    AliasEntry {
        pattern: "記憶",
        kind: AliasKind::Category,
        terms: &["memory"],
    },
    AliasEntry {
        pattern: "推理",
        kind: AliasKind::Category,
        terms: &["thinking", "sequential"],
    },
    AliasEntry {
        pattern: "思考",
        kind: AliasKind::Category,
        terms: &["thinking", "sequential"],
    },
    AliasEntry {
        pattern: "时间",
        kind: AliasKind::Category,
        terms: &["time"],
    },
    AliasEntry {
        pattern: "時間",
        kind: AliasKind::Category,
        terms: &["time"],
    },
    AliasEntry {
        pattern: "论文",
        kind: AliasKind::Category,
        terms: &["arxiv", "paper", "scholar"],
    },
    AliasEntry {
        pattern: "論文",
        kind: AliasKind::Category,
        terms: &["arxiv", "paper", "scholar"],
    },
    AliasEntry {
        pattern: "学术",
        kind: AliasKind::Category,
        terms: &["arxiv", "scholar", "paper"],
    },
    AliasEntry {
        pattern: "學術",
        kind: AliasKind::Category,
        terms: &["arxiv", "scholar", "paper"],
    },
    AliasEntry {
        pattern: "文献",
        kind: AliasKind::Category,
        terms: &["arxiv", "paper", "pubmed"],
    },
    AliasEntry {
        pattern: "聊天",
        kind: AliasKind::Category,
        terms: &["slack", "discord", "telegram"],
    },
    AliasEntry {
        pattern: "消息",
        kind: AliasKind::Category,
        terms: &["slack", "discord", "message"],
    },
    AliasEntry {
        pattern: "通讯",
        kind: AliasKind::Category,
        terms: &["slack", "telegram", "chat"],
    },
    AliasEntry {
        pattern: "会议",
        kind: AliasKind::Category,
        terms: &["meeting", "zoom"],
    },
    AliasEntry {
        pattern: "會議",
        kind: AliasKind::Category,
        terms: &["meeting", "zoom"],
    },
    AliasEntry {
        pattern: "支付",
        kind: AliasKind::Category,
        terms: &["stripe", "payment"],
    },
    AliasEntry {
        pattern: "账单",
        kind: AliasKind::Category,
        terms: &["billing", "stripe", "invoice"],
    },
    AliasEntry {
        pattern: "发票",
        kind: AliasKind::Category,
        terms: &["invoice", "billing"],
    },
    AliasEntry {
        pattern: "电商",
        kind: AliasKind::Category,
        terms: &["shopify", "ecommerce"],
    },
    AliasEntry {
        pattern: "電商",
        kind: AliasKind::Category,
        terms: &["shopify", "ecommerce"],
    },
    AliasEntry {
        pattern: "购物",
        kind: AliasKind::Category,
        terms: &["shop", "shopify", "ecommerce"],
    },
    AliasEntry {
        pattern: "客服",
        kind: AliasKind::Category,
        terms: &["zendesk", "support"],
    },
    AliasEntry {
        pattern: "工单",
        kind: AliasKind::Category,
        terms: &["jira", "linear", "zendesk"],
    },
    AliasEntry {
        pattern: "工單",
        kind: AliasKind::Category,
        terms: &["jira", "linear", "zendesk"],
    },
    AliasEntry {
        pattern: "数据分析",
        kind: AliasKind::Category,
        terms: &["analytics", "sql", "chart"],
    },
    AliasEntry {
        pattern: "可视化",
        kind: AliasKind::Category,
        terms: &["chart", "visual", "diagram"],
    },
    AliasEntry {
        pattern: "安全",
        kind: AliasKind::Category,
        terms: &["security", "scan"],
    },
    AliasEntry {
        pattern: "漏洞",
        kind: AliasKind::Category,
        terms: &["security", "cve", "scan"],
    },
    AliasEntry {
        pattern: "测试",
        kind: AliasKind::Category,
        terms: &["test", "playwright"],
    },
    AliasEntry {
        pattern: "測試",
        kind: AliasKind::Category,
        terms: &["test", "playwright"],
    },
    AliasEntry {
        pattern: "部署",
        kind: AliasKind::Category,
        terms: &["vercel", "deploy", "netlify"],
    },
    AliasEntry {
        pattern: "域名",
        kind: AliasKind::Category,
        terms: &["dns", "domain", "cloudflare"],
    },
    AliasEntry {
        pattern: "网盘",
        kind: AliasKind::Category,
        terms: &["drive", "storage"],
    },
    AliasEntry {
        pattern: "云盘",
        kind: AliasKind::Category,
        terms: &["drive", "storage"],
    },
    AliasEntry {
        pattern: "存储",
        kind: AliasKind::Category,
        terms: &["storage", "drive", "oss"],
    },
    AliasEntry {
        pattern: "存儲",
        kind: AliasKind::Category,
        terms: &["storage", "drive", "oss"],
    },
    AliasEntry {
        pattern: "短信",
        kind: AliasKind::Category,
        terms: &["sms", "twilio"],
    },
    AliasEntry {
        pattern: "简讯",
        kind: AliasKind::Category,
        terms: &["sms", "twilio"],
    },
    AliasEntry {
        pattern: "电话",
        kind: AliasKind::Category,
        terms: &["phone", "twilio", "voice"],
    },
    AliasEntry {
        pattern: "法律",
        kind: AliasKind::Category,
        terms: &["legal", "law"],
    },
    AliasEntry {
        pattern: "旅游",
        kind: AliasKind::Category,
        terms: &["travel", "trip", "flight"],
    },
    AliasEntry {
        pattern: "旅遊",
        kind: AliasKind::Category,
        terms: &["travel", "trip", "flight"],
    },
    AliasEntry {
        pattern: "机票",
        kind: AliasKind::Category,
        terms: &["flight", "travel"],
    },
    AliasEntry {
        pattern: "機票",
        kind: AliasKind::Category,
        terms: &["flight", "travel"],
    },
    AliasEntry {
        pattern: "酒店",
        kind: AliasKind::Category,
        terms: &["hotel", "travel"],
    },
    AliasEntry {
        pattern: "美食",
        kind: AliasKind::Category,
        terms: &["food", "restaurant"],
    },
    AliasEntry {
        pattern: "餐厅",
        kind: AliasKind::Category,
        terms: &["restaurant", "food"],
    },
    AliasEntry {
        pattern: "书籍",
        kind: AliasKind::Category,
        terms: &["book", "read"],
    },
    AliasEntry {
        pattern: "書籍",
        kind: AliasKind::Category,
        terms: &["book", "read"],
    },
    AliasEntry {
        pattern: "电子书",
        kind: AliasKind::Category,
        terms: &["book", "ebook"],
    },
    AliasEntry {
        pattern: "简历",
        kind: AliasKind::Category,
        terms: &["resume", "job"],
    },
    AliasEntry {
        pattern: "招聘",
        kind: AliasKind::Category,
        terms: &["job", "recruit", "hire"],
    },
    AliasEntry {
        pattern: "浏览器自动化",
        kind: AliasKind::Category,
        terms: &["playwright", "puppeteer", "browser"],
    },
    AliasEntry {
        pattern: "自动化",
        kind: AliasKind::Category,
        terms: &["automation", "workflow"],
    },
    AliasEntry {
        pattern: "自動化",
        kind: AliasKind::Category,
        terms: &["automation", "workflow"],
    },
    AliasEntry {
        pattern: "工作流",
        kind: AliasKind::Category,
        terms: &["workflow", "n8n"],
    },
    AliasEntry {
        pattern: "服务器",
        kind: AliasKind::Category,
        terms: &["server"],
    },
    AliasEntry {
        pattern: "伺服器",
        kind: AliasKind::Category,
        terms: &["server"],
    },
    AliasEntry {
        pattern: "云",
        kind: AliasKind::Category,
        terms: &["cloud"],
    },
    AliasEntry {
        pattern: "雲",
        kind: AliasKind::Category,
        terms: &["cloud"],
    },
];

/// Generic filler words ignored when other more specific terms already matched
/// in a mixed query (e.g. `飞书 mcp`, `飞书插件`, `高德工具`).
const CHINESE_NOISE_SUFFIXES: &[&str] = &[
    "服务器",
    "伺服器",
    "客户端",
    "客戶端",
    "插件",
    "工具",
    "服务",
    "服務",
    "接口",
    "助手",
    "官方",
];

const ASCII_GENERIC_STOPWORDS: &[&str] = &["mcp", "server", "plugin", "tool", "api"];

fn is_han_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

fn push_unique_term(target: &mut Vec<String>, seen: &mut HashSet<String>, term: &str) {
    let trimmed = term.trim();
    if trimmed.chars().count() < MCP_REGISTRY_MIN_QUERY_CHARS || !trimmed.is_ascii() {
        return;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if seen.insert(lowered.clone()) {
        target.push(lowered);
    }
}

/// Build an execution plan for one MCP catalog query.
pub fn plan_mcp_market_query(raw_query: Option<&str>) -> McpQueryPlan {
    let original = raw_query
        .map(str::trim)
        .unwrap_or_default()
        .chars()
        .take(MCP_REGISTRY_MAX_QUERY_CHARS)
        .collect::<String>();
    let original = original.trim().to_string();

    if original.is_empty() {
        return McpQueryPlan {
            original,
            upstream_queries: Vec::new(),
            boost_terms: Vec::new(),
            notice: None,
            is_search: false,
            rewritten: false,
        };
    }

    // Pure ASCII queries follow the official registry's own contract verbatim.
    if original.is_ascii() {
        if original.chars().count() >= MCP_REGISTRY_MIN_QUERY_CHARS {
            return McpQueryPlan {
                upstream_queries: vec![original.clone()],
                original,
                boost_terms: Vec::new(),
                notice: None,
                is_search: true,
                rewritten: false,
            };
        }
        return McpQueryPlan {
            original,
            upstream_queries: Vec::new(),
            boost_terms: Vec::new(),
            notice: Some(McpMarketSearchNotice::QueryTooShort),
            is_search: false,
            rewritten: false,
        };
    }

    expand_non_ascii_query(&original)
}

fn expand_non_ascii_query(original: &str) -> McpQueryPlan {
    let lowered = original.to_lowercase();

    // Match curated aliases longest-pattern-first while tracking consumed byte
    // spans so sub-patterns (e.g. `微信` inside `企业微信`) do not fire twice.
    let mut alias_indices: Vec<usize> = (0..CHINESE_ALIASES.len()).collect();
    alias_indices.sort_by(|&a, &b| {
        CHINESE_ALIASES[b]
            .pattern
            .len()
            .cmp(&CHINESE_ALIASES[a].pattern.len())
            .then_with(|| a.cmp(&b))
    });

    let mut consumed = vec![false; lowered.len()];
    let mut brand_matches: Vec<(usize, &'static [&'static str])> = Vec::new();
    let mut category_matches: Vec<(usize, &'static [&'static str])> = Vec::new();

    for idx in alias_indices {
        let entry = &CHINESE_ALIASES[idx];
        let pat = entry.pattern;
        let mut search_from = 0;
        while let Some(rel) = lowered[search_from..].find(pat) {
            let start = search_from + rel;
            let end = start + pat.len();
            search_from = end;
            if consumed[start..end].iter().any(|&used| used) {
                continue;
            }
            // Prevent matching an ASCII-leading pattern like `b站` in the
            // middle of an English word such as `web站`.
            if pat
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && start > 0
                && lowered[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric())
            {
                continue;
            }
            for flag in &mut consumed[start..end] {
                *flag = true;
            }
            match entry.kind {
                AliasKind::Brand => brand_matches.push((start, entry.terms)),
                AliasKind::Category => category_matches.push((start, entry.terms)),
            }
        }
    }

    brand_matches.sort_by_key(|(pos, _)| *pos);
    category_matches.sort_by_key(|(pos, _)| *pos);

    // Extract any explicit ASCII tokens from unconsumed parts of the query
    // (e.g. `notion` in `notion 笔记`, `12306` in `12306 火车票`, `mcp` in `飞书 mcp`).
    let mut explicit_specific: Vec<String> = Vec::new();
    let mut explicit_generic: Vec<String> = Vec::new();
    let mut seen_explicit = HashSet::new();
    let mut current_ascii = String::new();
    for (byte_idx, ch) in lowered.char_indices() {
        let is_consumed = consumed.get(byte_idx).copied().unwrap_or(false);
        if !is_consumed && (ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')) {
            current_ascii.push(ch);
        } else if !current_ascii.is_empty() {
            classify_ascii_token(
                &current_ascii,
                &mut explicit_specific,
                &mut explicit_generic,
                &mut seen_explicit,
            );
            current_ascii.clear();
        }
    }
    if !current_ascii.is_empty() {
        classify_ascii_token(
            &current_ascii,
            &mut explicit_specific,
            &mut explicit_generic,
            &mut seen_explicit,
        );
    }

    // Collect unconsumed Hanzi runs for pinyin fallback (after stripping
    // trailing filler suffixes like `插件` / `工具` / `服务`).
    let mut pinyin_terms: Vec<String> = Vec::new();
    let mut seen_pinyin = HashSet::new();
    let mut current_han = String::new();
    for (byte_idx, ch) in lowered.char_indices() {
        let is_consumed = consumed.get(byte_idx).copied().unwrap_or(false);
        if !is_consumed && is_han_char(ch) {
            current_han.push(ch);
        } else if !current_han.is_empty() {
            push_han_run_pinyin(&current_han, &mut pinyin_terms, &mut seen_pinyin);
            current_han.clear();
        }
    }
    if !current_han.is_empty() {
        push_han_run_pinyin(&current_han, &mut pinyin_terms, &mut seen_pinyin);
    }

    let mut upstream_queries: Vec<String> = Vec::new();
    let mut upstream_seen = HashSet::new();
    let mut boost_terms: Vec<String> = Vec::new();
    let mut boost_seen = HashSet::new();

    let has_specific = !explicit_specific.is_empty() || !brand_matches.is_empty();

    if has_specific {
        // Explicit ASCII terms (like `notion` or `mysql`) and brand aliases
        // (like `飞书` -> `feishu`, `lark`) drive the upstream search; any
        // accompanying category/pinyin terms only boost relevance so results
        // are not flooded with unrelated generic servers.
        for term in &explicit_specific {
            push_unique_term(&mut upstream_queries, &mut upstream_seen, term);
        }
        for (_, terms) in &brand_matches {
            for term in *terms {
                push_unique_term(&mut upstream_queries, &mut upstream_seen, term);
            }
        }
        for (_, terms) in &category_matches {
            for term in *terms {
                push_unique_term(&mut boost_terms, &mut boost_seen, term);
            }
        }
        for term in &pinyin_terms {
            push_unique_term(&mut boost_terms, &mut boost_seen, term);
        }
    } else if !category_matches.is_empty() {
        // Category-only query (e.g. `数据库`, `天气`, `浏览器`).
        for (_, terms) in &category_matches {
            for term in *terms {
                push_unique_term(&mut upstream_queries, &mut upstream_seen, term);
            }
        }
        for term in &pinyin_terms {
            push_unique_term(&mut boost_terms, &mut boost_seen, term);
        }
    } else if !pinyin_terms.is_empty() {
        // Unmapped Chinese brand or proper noun (e.g. `雪球` -> `xueqiu`,
        // `千帆` -> `qianfan`, `米家` -> `mijia`).
        for term in &pinyin_terms {
            push_unique_term(&mut upstream_queries, &mut upstream_seen, term);
        }
    } else {
        // Fallback if only generic ASCII tokens remained (e.g. `某个 mcp`).
        for term in &explicit_generic {
            push_unique_term(&mut upstream_queries, &mut upstream_seen, term);
        }
    }

    upstream_queries.truncate(MCP_REGISTRY_MAX_EXPANDED_QUERIES);

    if upstream_queries.is_empty() {
        return McpQueryPlan {
            original: original.to_string(),
            upstream_queries,
            boost_terms,
            notice: Some(McpMarketSearchNotice::NonAsciiUnsupported),
            is_search: true,
            rewritten: false,
        };
    }

    McpQueryPlan {
        original: original.to_string(),
        upstream_queries,
        boost_terms,
        notice: Some(McpMarketSearchNotice::TranslatedKeywords),
        is_search: true,
        rewritten: true,
    }
}

fn classify_ascii_token(
    raw: &str,
    specific: &mut Vec<String>,
    generic: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let trimmed = raw.trim_matches(|ch: char| matches!(ch, '-' | '_' | '.'));
    if trimmed.chars().count() < MCP_REGISTRY_MIN_QUERY_CHARS || !trimmed.is_ascii() {
        return;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if !seen.insert(lowered.clone()) {
        return;
    }
    if ASCII_GENERIC_STOPWORDS.contains(&lowered.as_str()) {
        generic.push(lowered);
    } else {
        specific.push(lowered);
    }
}

fn strip_chinese_noise(run: &str) -> &str {
    let mut current = run;
    loop {
        let mut stripped = false;
        for suffix in CHINESE_NOISE_SUFFIXES {
            if let Some(rest) = current.strip_suffix(suffix)
                && !rest.is_empty()
            {
                current = rest;
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    current
}

fn push_han_run_pinyin(run: &str, target: &mut Vec<String>, seen: &mut HashSet<String>) {
    let cleaned = strip_chinese_noise(run);
    if cleaned.is_empty() {
        return;
    }
    // Only emit a pinyin fallback when every character in the run resolves;
    // partial pinyin from Japanese kanji or rare symbols produces noisy hits.
    let Some(pinyin) = hanzi_to_pinyin(cleaned) else {
        return;
    };
    push_unique_term(target, seen, &pinyin);
}

/// Convert a Hanzi string into concatenated lowercase Mandarin pinyin without
/// tone marks. Returns `None` if any character is not in the lookup table.
pub fn hanzi_to_pinyin(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let table = pinyin_map();
    let mut out = String::with_capacity(text.chars().count() * 4);
    for ch in text.chars() {
        let syllable = table.get(&ch)?;
        out.push_str(syllable);
    }
    (!out.is_empty()).then_some(out)
}

/// Compute a relevance boost for a merged entry returned by an expanded query.
///
/// Higher scores rank first while keeping stable registry order on ties.
pub fn expanded_entry_boost(entry: &McpMarketEntry, plan: &McpQueryPlan) -> usize {
    let mut score = 0usize;
    let id_lower = entry.id.to_lowercase();
    let name_lower = entry.name.to_lowercase();
    let desc_lower = entry
        .description
        .as_deref()
        .map(str::to_lowercase)
        .unwrap_or_default();

    let original_lower = plan.original.to_lowercase();
    if !original_lower.is_empty()
        && (name_lower.contains(&original_lower) || desc_lower.contains(&original_lower))
    {
        score += 4;
    }
    for term in &plan.boost_terms {
        if id_lower.contains(term) || name_lower.contains(term) || desc_lower.contains(term) {
            score += 2;
        }
    }
    score
}

/// Merge pages from multiple expanded ASCII queries into one deduplicated,
/// relevance-ranked list.
pub fn merge_expanded_mcp_entries(
    batches: Vec<Vec<McpMarketEntry>>,
    plan: &McpQueryPlan,
    transport: Option<McpMarketTransportFilter>,
) -> Vec<McpMarketEntry> {
    let mut seen = HashSet::new();
    let mut ranked: Vec<(usize, usize, McpMarketEntry)> = Vec::new();
    for (source_rank, batch) in batches.into_iter().enumerate() {
        for entry in batch {
            if !transport.is_none_or(|filter| filter.matches(entry.transport)) {
                continue;
            }
            if seen.insert(entry.id.clone()) {
                let boost = expanded_entry_boost(&entry, plan);
                ranked.push((boost, source_rank, entry));
            }
        }
    }
    // Stable sort: higher relevance boost first, then earlier expanded keyword
    // priority, preserving upstream registry order on ties.
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, entry)| entry).collect()
}

fn pinyin_map() -> &'static HashMap<char, &'static str> {
    static MAP: LazyLock<HashMap<char, &'static str>> = LazyLock::new(|| {
        let mut map = HashMap::with_capacity(4096);
        for &(syllable, chars) in PINYIN_GROUPS {
            for ch in chars.chars() {
                map.entry(ch).or_insert(syllable);
            }
        }
        map
    });
    &MAP
}

/// Standard GB2312 Level-1 Hanzi grouped by Mandarin Pinyin syllable (plus a small
/// set of common tech/brand characters outside Level-1).
const PINYIN_GROUPS: &[(&str, &str)] = &[
    ("a", "啊阿"),
    ("ai", "埃挨哎唉哀皑癌蔼矮艾碍爱隘"),
    ("an", "鞍氨安俺按暗岸胺案"),
    ("ang", "肮昂盎"),
    ("ao", "凹敖熬翱袄傲奥懊澳"),
    ("ba", "芭捌扒叭吧笆八疤巴拔跋靶把耙坝霸罢爸"),
    ("bai", "白柏百摆佰败拜稗"),
    ("ban", "斑班搬扳般颁板版扮拌伴瓣半办绊"),
    ("bang", "邦帮梆榜膀绑棒磅蚌镑傍谤"),
    ("bao", "苞胞包褒剥薄雹保堡饱宝抱报暴豹鲍爆"),
    ("bei", "杯碑悲卑北辈背贝钡倍狈备惫焙被"),
    ("ben", "奔苯本笨"),
    ("beng", "崩绷甭泵蹦迸"),
    ("bi", "逼鼻比鄙笔彼碧蓖蔽毕毙毖币庇痹闭敝弊必辟壁臂避陛哔"),
    ("bian", "鞭边编贬扁便变卞辨辩辫遍"),
    ("biao", "标彪膘表"),
    ("bie", "鳖憋别瘪"),
    ("bin", "彬斌濒滨宾摈"),
    ("bing", "兵冰柄丙秉饼炳病并"),
    ("bo", "玻菠播拨钵波博勃搏铂箔伯帛舶脖膊渤泊驳捕卜"),
    ("bu", "哺补埠不布步簿部怖"),
    ("ca", "擦"),
    ("cai", "猜裁材才财睬踩采彩菜蔡"),
    ("can", "餐参蚕残惭惨灿"),
    ("cang", "苍舱仓沧藏"),
    ("cao", "操糙槽曹草"),
    ("ce", "厕策侧册测"),
    ("ceng", "层蹭"),
    ("cha", "插叉茬茶查碴搽察岔差诧"),
    ("chai", "拆柴豺"),
    ("chan", "搀掺蝉馋谗缠铲产阐颤禅"),
    ("chang", "昌猖场尝常长偿肠厂敞畅唱倡"),
    ("chao", "超抄钞朝嘲潮巢吵炒"),
    ("che", "车扯撤掣彻澈"),
    ("chen", "郴臣辰尘晨忱沉陈趁衬宸"),
    ("cheng", "撑称城橙成呈乘程惩澄诚承逞骋秤"),
    ("chi", "吃痴持匙池迟弛驰耻齿侈尺赤翅斥炽"),
    ("chong", "充冲虫崇宠"),
    ("chou", "抽酬畴踌稠愁筹仇绸瞅丑臭"),
    ("chu", "初出橱厨躇锄雏滁除楚础储矗搐触处"),
    ("chuai", "揣"),
    ("chuan", "川穿椽传船喘串"),
    ("chuang", "疮窗幢床闯创"),
    ("chui", "吹炊捶锤垂"),
    ("chun", "春椿醇唇淳纯蠢"),
    ("chuo", "戳绰"),
    ("ci", "疵茨磁雌辞慈瓷词此刺赐次"),
    ("cong", "聪葱囱匆从丛"),
    ("cou", "凑"),
    ("cu", "粗醋簇促"),
    ("cuan", "蹿篡窜"),
    ("cui", "摧崔催脆瘁粹淬翠"),
    ("cun", "村存寸"),
    ("cuo", "磋撮搓措挫错"),
    ("da", "搭达答瘩打大"),
    ("dai", "呆歹傣戴带殆代贷袋待逮怠"),
    ("dan", "耽担丹单郸掸胆旦氮但惮淡诞弹蛋"),
    ("dang", "当挡党荡档"),
    ("dao", "刀捣蹈倒岛祷导到稻悼道盗"),
    ("de", "德得的"),
    ("deng", "蹬灯登等瞪凳邓"),
    ("di", "堤低滴迪敌笛狄涤翟嫡抵底地蒂第帝弟递缔"),
    ("dian", "颠掂滇碘点典靛垫电佃甸店惦奠淀殿"),
    ("diao", "碉叼雕凋刁掉吊钓调"),
    ("die", "跌爹碟蝶迭谍叠"),
    ("ding", "丁盯叮钉顶鼎锭定订"),
    ("diu", "丢"),
    ("dong", "东冬董懂动栋侗恫冻洞"),
    ("dou", "兜抖斗陡豆逗痘"),
    ("du", "都督毒犊独读堵睹赌杜镀肚度渡妒"),
    ("duan", "端短锻段断缎"),
    ("dui", "堆兑队对"),
    ("dun", "墩吨蹲敦顿囤钝盾遁"),
    ("duo", "掇哆多夺垛躲朵跺舵剁惰堕"),
    ("e", "蛾峨鹅俄额讹娥恶厄扼遏鄂饿"),
    ("en", "恩"),
    ("er", "而儿耳尔饵洱二贰"),
    ("fa", "发罚筏伐乏阀法珐"),
    ("fan", "藩帆番翻樊矾钒繁凡烦反返范贩犯饭泛"),
    ("fang", "坊芳方肪房防妨仿访纺放"),
    ("fei", "菲非啡飞肥匪诽吠肺废沸费飛"),
    ("fen", "芬酚吩氛分纷坟焚汾粉奋份忿愤粪"),
    ("feng", "丰封枫蜂峰锋风疯烽逢冯缝讽奉凤"),
    ("fo", "佛"),
    ("fou", "否"),
    (
        "fu",
        "夫敷肤孵扶拂辐幅氟符伏俘服浮涪福袱弗甫抚辅俯釜斧脯腑府腐赴副覆赋复傅付阜父腹负富讣附妇缚咐",
    ),
    ("ga", "噶嘎"),
    ("gai", "该改概钙盖溉"),
    ("gan", "干甘杆柑竿肝赶感秆敢赣"),
    ("gang", "冈刚钢缸肛纲岗港杠"),
    ("gao", "篙皋高膏羔糕搞镐稿告"),
    ("ge", "哥歌搁戈鸽胳疙割革葛格蛤阁隔铬个各"),
    ("gei", "给"),
    ("gen", "根跟"),
    ("geng", "耕更庚羹埂耿梗"),
    ("gong", "工攻功恭龚供躬公宫弓巩汞拱贡共"),
    ("gou", "钩勾沟苟狗垢构购够"),
    ("gu", "辜菇咕箍估沽孤姑鼓古蛊骨谷股故顾固雇"),
    ("gua", "刮瓜剐寡挂褂"),
    ("guai", "乖拐怪"),
    ("guan", "棺关官冠观管馆罐惯灌贯"),
    ("guang", "光广逛"),
    ("gui", "瑰规圭硅归龟闺轨鬼诡癸桂柜跪贵刽"),
    ("gun", "辊滚棍"),
    ("guo", "锅郭国果裹过"),
    ("ha", "哈"),
    ("hai", "骸孩海氦亥害骇"),
    ("han", "酣憨邯韩含涵寒函喊罕翰撼捍旱憾悍焊汗汉"),
    ("hang", "夯杭航"),
    ("hao", "壕嚎豪毫郝好耗号浩昊"),
    ("he", "呵喝荷菏核禾和何合盒貉阂河涸赫褐鹤贺"),
    ("hei", "嘿黑"),
    ("hen", "痕很狠恨"),
    ("heng", "哼亨横衡恒"),
    ("hong", "轰哄烘虹鸿洪宏弘红紅"),
    ("hou", "喉侯猴吼厚候后"),
    ("hu", "呼乎忽瑚壶葫胡蝴狐糊湖弧虎唬护互沪户"),
    ("hua", "花哗华猾滑画划化话"),
    ("huai", "槐徊怀淮坏"),
    ("huan", "欢环桓还缓换患唤痪豢焕涣宦幻"),
    ("huang", "荒慌黄磺蝗簧皇凰惶煌晃幌恍谎"),
    ("hui", "灰挥辉徽恢蛔回毁悔慧卉惠晦贿秽会烩汇讳诲绘晖暉"),
    ("hun", "荤昏婚魂浑混"),
    ("huo", "豁活伙火获或惑霍货祸"),
    (
        "ji",
        "击圾基机畸稽积箕肌饥迹激讥鸡姬绩缉吉极棘辑籍集及急疾汲即嫉级挤几脊己蓟技冀季伎祭剂悸济寄寂计记既忌际妓继纪",
    ),
    ("jia", "嘉枷夹佳家加荚颊贾甲钾假稼价架驾嫁"),
    (
        "jian",
        "歼监坚尖笺间煎兼肩艰奸缄茧检柬碱硷拣捡简俭剪减荐槛鉴践贱见键箭件健舰剑饯渐溅涧建",
    ),
    ("jiang", "僵姜将浆江疆蒋桨奖讲匠酱降"),
    (
        "jiao",
        "蕉椒礁焦胶交郊浇骄娇嚼搅铰矫侥脚狡角饺缴绞剿教酵轿较叫窖",
    ),
    (
        "jie",
        "揭接皆秸街阶截劫节桔杰捷睫竭洁结解姐戒藉芥界借介疥诫届",
    ),
    ("jin", "巾筋斤金今津襟紧锦仅谨进靳晋禁近烬浸尽劲"),
    ("jing", "荆兢茎睛晶鲸京惊精粳经井警景颈静境敬镜径痉靖竟竞净"),
    ("jiong", "炯窘"),
    ("jiu", "揪究纠玖韭久灸九酒厩救旧臼舅咎就疚"),
    ("ju", "鞠拘狙疽居驹菊局咀矩举沮聚拒据巨具距踞锯俱句惧炬剧"),
    ("juan", "捐鹃娟倦眷卷绢"),
    ("jue", "撅攫抉掘倔爵觉决诀绝"),
    ("jun", "均菌钧军君峻俊竣浚郡骏"),
    ("ka", "喀咖卡咯"),
    ("kai", "开揩楷凯慨"),
    ("kan", "刊堪勘坎砍看"),
    ("kang", "康慷糠扛抗亢炕"),
    ("kao", "考拷烤靠"),
    ("ke", "坷苛柯棵磕颗科壳咳可渴克刻客课"),
    ("ken", "肯啃垦恳"),
    ("keng", "坑吭"),
    ("kong", "空恐孔控"),
    ("kou", "抠口扣寇"),
    ("ku", "枯哭窟苦酷库裤"),
    ("kua", "夸垮挎跨胯"),
    ("kuai", "块筷侩快"),
    ("kuan", "宽款"),
    ("kuang", "匡筐狂框矿眶旷况"),
    ("kui", "亏盔岿窥葵奎魁傀馈愧溃"),
    ("kun", "坤昆捆困鲲鯤"),
    ("kuo", "括扩廓阔"),
    ("la", "垃拉喇蜡腊辣啦"),
    ("lai", "莱来赖"),
    ("lan", "蓝婪栏拦篮阑兰澜谰揽览懒缆烂滥"),
    ("lang", "琅榔狼廊郎朗浪"),
    ("lao", "捞劳牢老佬姥酪烙涝"),
    ("le", "勒乐"),
    ("lei", "雷镭蕾磊累儡垒擂肋类泪"),
    ("leng", "棱楞冷"),
    (
        "li",
        "厘梨犁黎篱狸离漓理李里鲤礼莉荔吏栗丽厉励砾历利傈例俐痢立粒沥隶力璃哩",
    ),
    ("lia", "俩"),
    ("lian", "联莲连镰廉怜涟帘敛脸链恋炼练"),
    ("liang", "粮凉梁粱良两辆量晾亮谅"),
    ("liao", "撩聊僚疗燎寥辽潦了撂镣廖料"),
    ("lie", "列裂烈劣猎"),
    ("lin", "琳林磷霖临邻鳞淋凛赁吝拎麟"),
    ("ling", "玲菱零龄铃伶羚凌灵陵岭领另令"),
    ("liu", "溜琉榴硫馏留刘瘤流柳六"),
    ("long", "龙聋咙笼窿隆垄拢陇"),
    ("lou", "楼娄搂篓漏陋"),
    ("lu", "芦卢颅庐炉掳卤虏鲁麓碌露路赂鹿潞禄录陆戮"),
    ("lv", "驴吕铝侣旅履屡缕虑氯律率滤绿"),
    ("luan", "峦挛孪滦卵乱"),
    ("lue", "掠略"),
    ("lun", "抡轮伦仑沦纶论"),
    ("luo", "萝螺罗逻锣箩骡裸落洛骆络"),
    ("ma", "妈麻玛码蚂马骂嘛吗"),
    ("mai", "埋买麦卖迈脉"),
    ("man", "瞒馒蛮满蔓曼慢漫谩"),
    ("mang", "芒茫盲氓忙莽"),
    ("mao", "猫茅锚毛矛铆卯茂冒帽貌贸"),
    ("me", "么"),
    ("mei", "玫枚梅酶霉煤没眉媒镁每美昧寐妹媚"),
    ("men", "门闷们"),
    ("meng", "萌蒙檬盟锰猛梦孟"),
    ("mi", "眯醚靡糜迷谜弥米秘觅泌蜜密幂"),
    ("mian", "棉眠绵冕免勉娩缅面"),
    ("miao", "苗描瞄藐秒渺庙妙"),
    ("mie", "蔑灭"),
    ("min", "民抿皿敏悯闽"),
    ("ming", "明螟鸣铭名命茗"),
    ("miu", "谬"),
    ("mo", "摸摹蘑模膜磨摩魔抹末莫墨默沫漠寞陌"),
    ("mou", "谋牟某"),
    ("mu", "拇牡亩姆母墓暮幕募慕木目睦牧穆"),
    ("na", "拿哪呐钠那娜纳"),
    ("nai", "氖乃奶耐奈"),
    ("nan", "南男难"),
    ("nang", "囊"),
    ("nao", "挠脑恼闹淖"),
    ("ne", "呢"),
    ("nei", "馁内"),
    ("nen", "嫩"),
    ("neng", "能"),
    ("ni", "妮霓倪泥尼拟你匿腻逆溺"),
    ("nian", "蔫拈年碾撵捻念"),
    ("niang", "娘酿"),
    ("niao", "鸟尿"),
    ("nie", "捏聂孽啮镊镍涅"),
    ("nin", "您"),
    ("ning", "柠狞凝宁拧泞"),
    ("niu", "牛扭钮纽"),
    ("nong", "脓浓农弄"),
    ("nu", "奴努怒"),
    ("nv", "女"),
    ("nuan", "暖"),
    ("nue", "虐疟"),
    ("nuo", "挪懦糯诺"),
    ("o", "哦"),
    ("ou", "欧鸥殴藕呕偶沤"),
    ("pa", "啪趴爬帕怕琶"),
    ("pai", "拍排牌徘湃派"),
    ("pan", "攀潘盘磐盼畔判叛"),
    ("pang", "乓庞旁耪胖"),
    ("pao", "抛咆刨炮袍跑泡"),
    ("pei", "呸胚培裴赔陪配佩沛"),
    ("pen", "喷盆"),
    ("peng", "砰抨烹澎彭蓬棚硼篷膨朋鹏捧碰鵬"),
    ("pi", "坯砒霹批披劈琵毗啤脾疲皮匹痞僻屁譬"),
    ("pian", "篇偏片骗"),
    ("piao", "飘漂瓢票"),
    ("pie", "撇瞥"),
    ("pin", "拼频贫品聘"),
    ("ping", "乒坪苹萍平凭瓶评屏"),
    ("po", "坡泼颇婆破魄迫粕"),
    ("pou", "剖"),
    ("pu", "扑铺仆莆葡菩蒲埔朴圃普浦谱曝瀑"),
    (
        "qi",
        "期欺栖戚妻七凄漆柒沏其棋奇歧畦崎脐齐旗祈祁骑起岂乞企启契砌器气迄弃汽泣讫麒",
    ),
    ("qia", "掐恰洽"),
    ("qian", "牵扦钎铅千迁签仟谦乾黔钱钳前潜遣浅谴堑嵌欠歉"),
    ("qiang", "枪呛腔羌墙蔷强抢"),
    ("qiao", "橇锹敲悄桥瞧乔侨巧鞘撬翘峭俏窍"),
    ("qie", "切茄且怯窃"),
    ("qin", "钦侵亲秦琴勤芹擒禽寝沁"),
    ("qing", "青轻氢倾卿清擎晴氰情顷请庆"),
    ("qiong", "琼穷"),
    ("qiu", "秋丘邱球求囚酋泅"),
    ("qu", "趋区蛆曲躯屈驱渠取娶龋趣去"),
    ("quan", "圈颧权醛泉全痊拳犬券劝"),
    ("que", "缺炔瘸却鹊榷确雀"),
    ("qun", "裙群"),
    ("ran", "然燃冉染"),
    ("rang", "瓤壤攘嚷让"),
    ("rao", "饶扰绕"),
    ("re", "惹热"),
    ("ren", "壬仁人忍韧任认刃妊纫"),
    ("reng", "扔仍"),
    ("ri", "日"),
    ("rong", "戎茸蓉荣融熔溶容绒冗"),
    ("rou", "揉柔肉"),
    ("ru", "茹蠕儒孺如辱乳汝入褥"),
    ("ruan", "软阮"),
    ("rui", "蕊瑞锐睿"),
    ("run", "闰润"),
    ("ruo", "若弱"),
    ("sa", "撒洒萨"),
    ("sai", "腮鳃塞赛"),
    ("san", "三叁伞散"),
    ("sang", "桑嗓丧"),
    ("sao", "搔骚扫嫂"),
    ("se", "瑟色涩"),
    ("sen", "森"),
    ("seng", "僧"),
    ("sha", "莎砂杀刹沙纱傻啥煞"),
    ("shai", "筛晒"),
    ("shan", "珊苫杉山删煽衫闪陕擅赡膳善汕扇缮"),
    ("shang", "墒伤商赏晌上尚裳"),
    ("shao", "梢捎稍烧芍勺韶少哨邵绍"),
    ("she", "奢赊蛇舌舍赦摄射慑涉社设"),
    ("shen", "砷申呻伸身深娠绅神沈审婶甚肾慎渗"),
    ("sheng", "声生甥牲升绳省盛剩胜圣昇"),
    (
        "shi",
        "师失狮施湿诗尸虱十石拾时什食蚀实识史矢使屎驶始式示士世柿事拭誓逝势是嗜噬适仕侍释饰氏市恃室视试",
    ),
    ("shou", "收手首守寿授售受瘦兽"),
    (
        "shu",
        "蔬枢梳殊抒输叔舒淑疏书赎孰熟薯暑曙署蜀黍鼠属术述树束戍竖墅庶数漱恕書",
    ),
    ("shua", "刷耍"),
    ("shuai", "摔衰甩帅"),
    ("shuan", "栓拴"),
    ("shuang", "霜双爽"),
    ("shui", "谁水睡税"),
    ("shun", "吮瞬顺舜"),
    ("shuo", "说硕朔烁"),
    ("si", "斯撕嘶思私司丝死肆寺嗣四伺似饲巳"),
    ("song", "松耸怂颂送宋讼诵"),
    ("sou", "搜艘擞"),
    ("su", "嗽苏酥俗素速粟僳塑溯宿诉肃"),
    ("suan", "酸蒜算"),
    ("sui", "虽隋随绥髓碎岁穗遂隧祟"),
    ("sun", "孙损笋"),
    ("suo", "蓑梭唆缩琐索锁所"),
    ("ta", "塌他它她塔獭挞蹋踏"),
    ("tai", "胎苔抬台泰酞太态汰"),
    ("tan", "坍摊贪瘫滩坛檀痰潭谭谈坦毯袒碳探叹炭"),
    ("tang", "汤塘搪堂棠膛唐糖倘躺淌趟烫"),
    ("tao", "掏涛滔绦萄桃逃淘陶讨套"),
    ("te", "特"),
    ("teng", "藤腾疼誊騰"),
    ("ti", "梯剔踢锑提题蹄啼体替嚏惕涕剃屉"),
    ("tian", "天添填田甜恬舔腆"),
    ("tiao", "挑条迢眺跳"),
    ("tie", "贴铁帖"),
    ("ting", "厅听烃汀廷停亭庭挺艇"),
    ("tong", "通桐酮瞳同铜彤童桶捅筒统痛"),
    ("tou", "偷投头透"),
    ("tu", "凸秃突图徒途涂屠土吐兔"),
    ("tuan", "湍团"),
    ("tui", "推颓腿蜕褪退"),
    ("tun", "吞屯臀"),
    ("tuo", "拖托脱鸵陀驮驼椭妥拓唾"),
    ("wa", "挖哇蛙洼娃瓦袜"),
    ("wai", "歪外"),
    ("wan", "豌弯湾玩顽丸烷完碗挽晚皖惋宛婉万腕"),
    ("wang", "汪王亡枉网往旺望忘妄"),
    (
        "wei",
        "威巍微危韦违桅围唯惟为潍维苇萎委伟伪尾纬未蔚味畏胃喂魏位渭谓尉慰卫",
    ),
    ("wen", "瘟温蚊文闻纹吻稳紊问"),
    ("weng", "嗡翁瓮"),
    ("wo", "挝蜗涡窝我斡卧握沃"),
    (
        "wu",
        "巫呜钨乌污诬屋无芜梧吾吴毋武五捂午舞伍侮坞戊雾晤物勿务悟误",
    ),
    (
        "xi",
        "昔熙析西硒矽晰嘻吸锡牺稀息希悉膝夕惜熄烯溪汐犀檄袭席习媳喜铣洗系隙戏细",
    ),
    ("xia", "瞎虾匣霞辖暇峡侠狭下厦夏吓"),
    (
        "xian",
        "掀锨先仙鲜纤咸贤衔舷闲涎弦嫌显险现献县腺馅羡宪陷限线",
    ),
    ("xiang", "相厢镶香箱襄湘乡翔祥详想响享项巷橡像向象"),
    ("xiao", "萧硝霄削哮嚣销消宵淆晓小孝校肖啸笑效"),
    ("xie", "楔些歇蝎鞋协挟携邪斜胁谐写械卸蟹懈泄泻谢屑"),
    ("xin", "薪芯锌欣辛新忻心信衅鑫"),
    ("xing", "星腥猩惺兴刑型形邢行醒幸杏性姓"),
    ("xiong", "兄凶胸匈汹雄熊"),
    ("xiu", "休修羞朽嗅锈秀袖绣"),
    ("xu", "墟戌需虚嘘须徐许蓄酗叙旭序畜恤絮婿绪续"),
    ("xuan", "轩喧宣悬旋玄选癣眩绚炫"),
    ("xue", "靴薛学穴雪血"),
    ("xun", "勋熏循旬询寻驯巡殉汛训讯逊迅訊"),
    ("ya", "压押鸦鸭呀丫芽牙蚜崖衙涯雅哑亚讶"),
    (
        "yan",
        "焉咽阉烟淹盐严研蜒岩延言颜阎炎沿奄掩眼衍演艳堰燕厌砚雁唁彦焰宴谚验",
    ),
    ("yang", "殃央鸯秧杨扬佯疡羊洋阳氧仰痒养样漾"),
    ("yao", "邀腰妖瑶摇尧遥窑谣姚咬舀药要耀曜"),
    ("ye", "椰噎耶爷野冶也页掖业叶曳腋夜液烨燁"),
    (
        "yi",
        "一壹医揖铱依伊衣颐夷遗移仪胰疑沂宜姨彝椅蚁倚已乙矣以艺抑易邑屹亿役臆逸肄疫亦裔意毅忆义益溢诣议谊译异翼翌绎",
    ),
    ("yin", "茵荫因殷音阴姻吟银淫寅饮尹引隐印"),
    ("ying", "英樱婴鹰应缨莹萤营荧蝇迎赢盈影颖硬映"),
    ("yo", "哟"),
    ("yong", "拥佣臃痈庸雍踊蛹咏泳涌永恿勇用"),
    ("you", "幽优悠忧尤由邮铀犹油游酉有友右佑釉诱又幼"),
    (
        "yu",
        "迂淤于盂榆虞愚舆余俞逾鱼愉渝渔隅予娱雨与屿禹宇语羽玉域芋郁吁遇喻峪御愈欲狱育誉浴寓裕预豫驭",
    ),
    ("yuan", "鸳渊冤元垣袁原援辕园员圆猿源缘远苑愿怨院"),
    ("yue", "曰约越跃钥岳粤月悦阅"),
    ("yun", "耘云郧匀陨允运蕴酝晕韵孕雲"),
    ("za", "匝砸杂"),
    ("zai", "栽哉灾宰载再在"),
    ("zan", "咱攒暂赞"),
    ("zang", "赃脏葬"),
    ("zao", "遭糟凿藻枣早澡蚤躁噪造皂灶燥"),
    ("ze", "责择则泽"),
    ("zei", "贼"),
    ("zen", "怎"),
    ("zeng", "增憎曾赠"),
    ("zha", "扎喳渣札轧铡闸眨栅榨咋乍炸诈"),
    ("zhai", "摘斋宅窄债寨"),
    ("zhan", "瞻毡詹粘沾盏斩辗崭展蘸栈占战站湛绽"),
    ("zhang", "樟章彰漳张掌涨杖丈帐账仗胀瘴障"),
    ("zhao", "招昭找沼赵照罩兆肇召"),
    ("zhe", "遮折哲蛰辙者锗蔗这浙"),
    ("zhen", "珍斟真甄砧臻贞针侦枕疹诊震振镇阵"),
    ("zheng", "蒸挣睁征狰争怔整拯正政帧症郑证"),
    (
        "zhi",
        "芝枝支吱蜘知肢脂汁之织职直植殖执值侄址指止趾只旨纸志挚掷至致置帜峙制智秩稚质炙痔滞治窒",
    ),
    ("zhong", "中盅忠钟衷终种肿重仲众"),
    ("zhou", "舟周州洲诌粥轴肘帚咒皱宙昼骤"),
    (
        "zhu",
        "珠株蛛朱猪诸诛逐竹烛煮拄瞩嘱主著柱助蛀贮铸筑住注祝驻",
    ),
    ("zhua", "抓爪"),
    ("zhuai", "拽"),
    ("zhuan", "专砖转撰赚篆"),
    ("zhuang", "桩庄装妆撞壮状"),
    ("zhui", "椎锥追赘坠缀"),
    ("zhun", "谆准"),
    ("zhuo", "捉拙卓桌琢茁酌啄着灼浊"),
    ("zi", "兹咨资姿滋淄孜紫仔籽滓子自渍字"),
    ("zong", "鬃棕踪宗综总纵"),
    ("zou", "邹走奏揍"),
    ("zu", "租足卒族祖诅阻组"),
    ("zuan", "钻纂"),
    ("zui", "嘴醉最罪"),
    ("zun", "尊遵"),
    ("zuo", "昨左佐柞做作坐座"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::McpServerTransportKind;

    fn sample_entry(id: &str, name: &str, description: Option<&str>) -> McpMarketEntry {
        McpMarketEntry {
            id: id.to_string(),
            name: name.to_string(),
            description: description.map(str::to_string),
            homepage: None,
            transport: McpServerTransportKind::Stdio,
            command: Some("npx".to_string()),
            args: Vec::new(),
            url: None,
            env: Vec::new(),
            version: None,
            author: None,
            repository: None,
            package_kind: Some("npm".to_string()),
            status: Some("active".to_string()),
            updated_at: None,
            icon_url: None,
        }
    }

    #[test]
    fn empty_and_ascii_queries_preserve_official_registry_contract() {
        let empty = plan_mcp_market_query(Some("   "));
        assert!(!empty.is_search);
        assert!(empty.upstream_queries.is_empty());
        assert_eq!(empty.notice, None);

        let ascii = plan_mcp_market_query(Some("  feishu "));
        assert!(ascii.is_search);
        assert!(!ascii.rewritten);
        assert_eq!(ascii.upstream_queries, vec!["feishu"]);
        assert!(ascii.effective_queries().is_empty());
        assert_eq!(ascii.notice, None);

        let short = plan_mcp_market_query(Some("ai"));
        assert!(!short.is_search);
        assert!(short.upstream_queries.is_empty());
        assert_eq!(short.notice, Some(McpMarketSearchNotice::QueryTooShort));
    }

    #[test]
    fn chinese_two_char_brand_queries_expand_instead_of_browsing() {
        let feishu = plan_mcp_market_query(Some("飞书"));
        assert!(feishu.is_search);
        assert!(feishu.rewritten);
        assert_eq!(feishu.upstream_queries, vec!["feishu", "lark"]);
        assert_eq!(feishu.effective_queries(), vec!["feishu", "lark"]);
        assert_eq!(
            feishu.notice,
            Some(McpMarketSearchNotice::TranslatedKeywords)
        );

        let trad_feishu = plan_mcp_market_query(Some("飛書"));
        assert_eq!(trad_feishu.upstream_queries, vec!["feishu", "lark"]);

        let wechat = plan_mcp_market_query(Some("微信"));
        assert_eq!(wechat.upstream_queries, vec!["wechat", "weixin"]);

        let amap = plan_mcp_market_query(Some("高德"));
        assert_eq!(amap.upstream_queries, vec!["amap"]);

        let bilibili = plan_mcp_market_query(Some("B站"));
        assert_eq!(bilibili.upstream_queries, vec!["bilibili"]);
    }

    #[test]
    fn compound_brand_plus_category_keeps_brand_upstream_and_boosts_category() {
        let plan = plan_mcp_market_query(Some("飞书文档"));
        assert_eq!(plan.upstream_queries, vec!["feishu", "lark"]);
        assert!(plan.boost_terms.contains(&"docs".to_string()));
        assert!(plan.boost_terms.contains(&"markdown".to_string()));

        let doc_entry = sample_entry(
            "io.github.huandu/feishu-markdown-mcp",
            "feishu-markdown-mcp",
            Some("MCP server for Feishu Markdown"),
        );
        let generic_entry = sample_entry(
            "io.github.example/feishu-bot",
            "Feishu Bot",
            Some("Send alerts to Feishu"),
        );
        assert!(
            expanded_entry_boost(&doc_entry, &plan) > expanded_entry_boost(&generic_entry, &plan)
        );
    }

    #[test]
    fn mixed_ascii_and_chinese_prefers_specific_ascii_and_ignores_generic_mcp() {
        let notion = plan_mcp_market_query(Some("notion 笔记"));
        assert_eq!(notion.upstream_queries, vec!["notion"]);
        assert!(notion.boost_terms.contains(&"notes".to_string()));

        let feishu_mcp = plan_mcp_market_query(Some("飞书 mcp"));
        assert_eq!(feishu_mcp.upstream_queries, vec!["feishu", "lark"]);

        let web_not_bilibili = plan_mcp_market_query(Some("web站"));
        assert_eq!(web_not_bilibili.upstream_queries, vec!["web"]);
    }

    #[test]
    fn category_only_and_pinyin_fallback_queries_expand_cleanly() {
        let db = plan_mcp_market_query(Some("数据库"));
        assert_eq!(db.upstream_queries, vec!["database", "postgres", "mysql"]);
        assert_eq!(db.notice, Some(McpMarketSearchNotice::TranslatedKeywords));

        let xueqiu = plan_mcp_market_query(Some("雪球"));
        assert_eq!(xueqiu.upstream_queries, vec!["xueqiu"]);
        assert_eq!(
            xueqiu.notice,
            Some(McpMarketSearchNotice::TranslatedKeywords)
        );

        let feiniu_plugin = plan_mcp_market_query(Some("飞牛插件"));
        assert_eq!(feiniu_plugin.upstream_queries, vec!["feiniu"]);
    }

    #[test]
    fn unmappable_non_ascii_queries_report_unsupported_instead_of_browsing() {
        for raw in ["天気", "날씨", "🚀", "图"] {
            let plan = plan_mcp_market_query(Some(raw));
            assert!(plan.is_search, "{raw} should stay a search, not a browse");
            assert!(
                plan.upstream_queries.is_empty(),
                "{raw} should not emit partial upstream queries"
            );
            assert_eq!(
                plan.notice,
                Some(McpMarketSearchNotice::NonAsciiUnsupported),
                "{raw} should carry NonAsciiUnsupported"
            );
        }
    }

    #[test]
    fn pinyin_table_covers_audited_edge_boundaries() {
        assert_eq!(hanzi_to_pinyin("剖析").as_deref(), Some("pouxi"));
        assert_eq!(hanzi_to_pinyin("迂回").as_deref(), Some("yuhui"));
        assert_eq!(hanzi_to_pinyin("小红书").as_deref(), Some("xiaohongshu"));
        assert_eq!(hanzi_to_pinyin("飞书").as_deref(), Some("feishu"));
        assert_eq!(hanzi_to_pinyin("天気"), None);
    }
}
