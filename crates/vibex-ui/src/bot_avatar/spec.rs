//! Silhouette specification schema, strict geometry validation, and curated
//! procedural avatar silhouette gallery presets.

use serde::{Deserialize, Serialize};
use vibex_core::{BotAvatarColor, BotSilhouetteEyes, BotSilhouetteSpec};

use super::motion::BotIdlePersonality;

pub use vibex_core::bot::silhouette::{
    AVATAR_VIEWBOX_SIZE, BASE_EYE_RADIUS, MIN_EYE_EDGE_CLEARANCE, ValidatedSilhouette,
    validate_silhouette,
};

/// Curated preset avatar entry pairing a clean silhouette with a signature color,
/// ambient personality, localized labels/traits/bios, and starter nickname suggestions.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetAvatarSpec {
    pub spec: BotSilhouetteSpec,
    pub default_color: BotAvatarColor,
    pub label_en: &'static str,
    pub label_zh_cn: &'static str,
    pub label_zh_tw: &'static str,
    pub trait_en: &'static str,
    pub trait_zh_cn: &'static str,
    pub trait_zh_tw: &'static str,
    pub bio_en: &'static str,
    pub bio_zh_cn: &'static str,
    pub bio_zh_tw: &'static str,
    pub sample_names_en: &'static [&'static str],
    pub sample_names_zh: &'static [&'static str],
    pub personality: BotIdlePersonality,
    /// Subtle vertical stagger (in logical pixels) on the adoption parade stage.
    pub stage_y_bias: f32,
    /// Subtle resting tilt bias (radians) on the adoption parade stage.
    pub stage_tilt_bias: f32,
}

/// Legacy fallback description previously written when creating a Bot without an
/// explicit bio or template.
pub const LEGACY_DEFAULT_BOT_DESCRIPTION: &str = "Persistent engineering Bot";

/// Returns `true` when `description` is blank or the legacy generic fallback.
pub fn is_generic_bot_description(description: &str) -> bool {
    let trimmed = description.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case(LEGACY_DEFAULT_BOT_DESCRIPTION)
}

/// Interchange JSON format for importing/exporting a custom avatar silhouette.
///
/// Accepts either nested `{ version, id, name, body: { path }, eyes: { x, y, spacing, scale } }`
/// or flat `BotSilhouetteSpec` `{ id, name, bodyPath, eyes }` when parsing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSilhouetteJson {
    #[serde(default = "default_schema_version")]
    pub version: u32,
    pub id: String,
    pub name: String,
    pub body: BotSilhouetteBodyJson,
    pub eyes: BotSilhouetteEyes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSilhouetteBodyJson {
    pub path: String,
}

fn default_schema_version() -> u32 {
    1
}

impl From<&BotSilhouetteSpec> for BotSilhouetteJson {
    fn from(spec: &BotSilhouetteSpec) -> Self {
        Self {
            version: 1,
            id: spec.id.clone(),
            name: spec.name.clone(),
            body: BotSilhouetteBodyJson {
                path: spec.body_path.clone(),
            },
            eyes: spec.eyes,
        }
    }
}

impl From<BotSilhouetteJson> for BotSilhouetteSpec {
    fn from(doc: BotSilhouetteJson) -> Self {
        Self {
            id: doc.id,
            name: doc.name,
            body_path: doc.body.path,
            eyes: doc.eyes,
        }
    }
}

/// Parses a custom silhouette JSON string into a validated `BotSilhouetteSpec`.
pub fn parse_silhouette_json(raw: &str) -> Result<ValidatedSilhouette, Vec<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(vec!["Silhouette JSON is empty.".to_string()]);
    }

    let spec = if let Ok(doc) = serde_json::from_str::<BotSilhouetteJson>(trimmed) {
        if doc.version != 1 {
            return Err(vec![format!(
                "Unsupported silhouette schema version {} (expected 1).",
                doc.version
            )]);
        }
        BotSilhouetteSpec::from(doc)
    } else if let Ok(flat) = serde_json::from_str::<BotSilhouetteSpec>(trimmed) {
        flat
    } else {
        let err = serde_json::from_str::<BotSilhouetteJson>(trimmed)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "Invalid JSON payload.".to_string());
        return Err(vec![format!("Invalid silhouette JSON: {err}")]);
    };

    validate_silhouette(&spec)
}

/// Serializes a `BotSilhouetteSpec` into pretty interchange JSON.
pub fn to_silhouette_json(spec: &BotSilhouetteSpec) -> String {
    serde_json::to_string_pretty(&BotSilhouetteJson::from(spec)).unwrap_or_default()
}

/// Curated lineup of 15 expressive, color-varied preset avatars shown in the
/// interactive Bot Adoption Studio & Inspector carousel picker.
///
/// Opens with the 4 classic flagship silhouettes (Orb, Capsule, sitting Kitty,
/// sitting Puppy) followed by 11 expressive companions. Colors are arranged so
/// adjacent items (including across the wrap-around seam) never share a color.
pub fn gallery_presets() -> Vec<PresetAvatarSpec> {
    vec![
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-orb".to_string(),
                name: "Orb".to_string(),
                // Exact circle silhouette (auto-revolves into a true 3D sphere)
                body_path: "M 50 14 A 36 36 0 1 1 50 86 A 36 36 0 1 1 50 14 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 50.0,
                    spacing: 22.0,
                    scale: 1.12,
                },
            },
            default_color: BotAvatarColor::Coral,
            label_en: "Orb",
            label_zh_cn: "圆宝",
            label_zh_tw: "圓寶",
            trait_en: "Warm and steady, always right on time",
            trait_zh_cn: "温润踏实 · 总能接住你的想法",
            trait_zh_tw: "溫潤踏實 · 總能接住你的想法",
            bio_en: "A warm, steady companion who keeps your ideas organized, tracks tasks reliably, and remembers key context.",
            bio_zh_cn: "温润踏实的常驻伙伴，随时接住你的想法，稳妥推进待办并记住关键上下文。",
            bio_zh_tw: "溫潤踏實的常駐夥伴，隨時接住你的想法，穩妥推進待辦並記住關鍵脈絡。",
            sample_names_en: &["Mochi", "Pebble", "Sora"],
            sample_names_zh: &["圆宝", "团子", "糯米"],
            personality: BotIdlePersonality::GentleRoll,
            stage_y_bias: -5.0,
            stage_tilt_bias: -0.02,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-capsule".to_string(),
                name: "Capsule".to_string(),
                // Exact horizontal pill silhouette (auto-revolves around horizontal axis)
                body_path: "M 37 24 H 63 A 26 26 0 0 1 63 76 H 37 A 26 26 0 0 1 37 24 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 50.0,
                    spacing: 19.0,
                    scale: 1.04,
                },
            },
            default_color: BotAvatarColor::Emerald,
            label_en: "Capsule",
            label_zh_cn: "胶囊",
            label_zh_tw: "膠囊",
            trait_en: "Zippy, upbeat, and quick to jump in",
            trait_zh_cn: "利落轻快 · 随时准备出发",
            trait_zh_tw: "俐落輕快 · 隨時準備出發",
            bio_en: "A nimble, fast-moving helper built for quick turnarounds, concise answers, and unblocking daily work.",
            bio_zh_cn: "利落轻快的行动派搭档，擅长快速响应、直奔重点并帮你迅速扫清日常卡点。",
            bio_zh_tw: "俐落輕快的行動派搭檔，擅長快速回應、直奔重點並幫你迅速掃清日常卡點。",
            sample_names_en: &["Kip", "Bean", "Sprout"],
            sample_names_zh: &["小胶囊", "青豆", "跳跳"],
            personality: BotIdlePersonality::PillBounce,
            stage_y_bias: 7.0,
            stage_tilt_bias: -0.14,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-kitty".to_string(),
                name: "Kitty".to_string(),
                // 5-part sitting cat: symmetric plush head + left/right rounded ears + sitting torso + curved upright tail
                body_path: "M 46 22 C 67 22 79 31 79 45 C 79 58 66 66 46 66 C 26 66 13 58 13 45 C 13 31 25 22 46 22 Z M 16 36 C 14 25 15 11 20 10 C 26 9 33 17 38 28 L 28 38 Z M 54 28 C 59 17 66 9 72 10 C 77 11 78 25 76 36 L 64 38 Z M 46 54 C 60 54 71 65 71 78 C 71 86 64 89 46 89 C 28 89 21 86 21 78 C 21 65 32 54 46 54 Z M 64 76 C 72 76 77 72 77 62 C 77 56 86 56 86 62 C 86 78 78 86 64 86 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 46.0,
                    y: 44.0,
                    spacing: 18.0,
                    scale: 1.06,
                },
            },
            default_color: BotAvatarColor::Amber,
            label_en: "Kitty",
            label_zh_cn: "小猫",
            label_zh_tw: "小貓",
            trait_en: "Curious and sharp-eyed, catches every detail",
            trait_zh_cn: "好奇敏锐 · 擅于发现细微之处",
            trait_zh_tw: "好奇敏銳 · 擅於發現細微之處",
            bio_en: "A sharp-eyed observer who catches subtle edge cases, reviews details carefully, and spots hidden clues.",
            bio_zh_cn: "好奇敏锐的细节捕手，擅长发现隐蔽问题、审视边界情况并帮你把控品质。",
            bio_zh_tw: "好奇敏銳的細節捕手，擅長發現隱蔽問題、審視邊界情況並幫你把控品質。",
            sample_names_en: &["Milo", "Neko", "Ginger"],
            sample_names_zh: &["橘子", "咪噜", "小橘"],
            personality: BotIdlePersonality::CuriousTilt,
            stage_y_bias: -7.0,
            stage_tilt_bias: 0.03,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-puppy".to_string(),
                name: "Puppy".to_string(),
                // 5-part sitting puppy: symmetric head + floppy left/right ears + sitting torso + perky tail
                body_path: "M 46 18 C 63 18 74 28 74 42 C 74 55 63 63 46 63 C 29 63 18 55 18 42 C 18 28 29 18 46 18 Z M 25 27 C 28 31 26 49 21 57 C 17 61 11 59 10 52 C 9 42 15 26 25 27 Z M 67 27 C 77 26 83 42 82 52 C 81 59 75 61 71 57 C 66 49 64 31 67 27 Z M 46 53 C 60 53 70 64 70 78 C 70 86 63 89 46 89 C 29 89 22 86 22 78 C 22 64 32 53 46 53 Z M 64 75 C 71 73 75 68 79 62 C 82 58 88 61 86 67 C 83 77 75 84 64 84 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 46.0,
                    y: 42.0,
                    spacing: 18.0,
                    scale: 1.04,
                },
            },
            default_color: BotAvatarColor::Monochrome,
            label_en: "Puppy",
            label_zh_cn: "小狗",
            label_zh_tw: "小狗",
            trait_en: "Loyal and cheerful, loves tackling tasks together",
            trait_zh_cn: "热情靠谱 · 永远元气满满地回应你",
            trait_zh_tw: "熱情靠譜 · 永遠元氣滿滿地回應你",
            bio_en: "An upbeat, dependable teammate who stays on top of follow-ups and enthusiastically tackles tasks alongside you.",
            bio_zh_cn: "热情靠谱的元气队友，盯紧每一项进展、及时跟进反馈，陪你把事情一件件落地。",
            bio_zh_tw: "熱情靠譜的元氣隊友，盯緊每一項進展、及時跟進回饋，陪你把事情一件件落地。",
            sample_names_en: &["Biscuit", "Sunny", "Poko"],
            sample_names_zh: &["旺财", "饼干", "小柴"],
            personality: BotIdlePersonality::PuppyWag,
            stage_y_bias: 5.0,
            stage_tilt_bias: 0.04,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-cloud".to_string(),
                name: "Cloud".to_string(),
                // 4-part billowing cumulus cloud: three round puffs + rounded pill base
                body_path: "M 48 16 A 22 22 0 1 1 48 60 A 22 22 0 1 1 48 16 Z M 28 37 A 20 20 0 1 1 28 77 A 20 20 0 1 1 28 37 Z M 72 39 A 19 19 0 1 1 72 77 A 19 19 0 1 1 72 39 Z M 28 45 H 72 A 17 17 0 0 1 72 79 H 28 A 17 17 0 0 1 28 45 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 58.0,
                    spacing: 21.0,
                    scale: 1.02,
                },
            },
            default_color: BotAvatarColor::Sky,
            label_en: "Cloud",
            label_zh_cn: "云朵",
            label_zh_tw: "雲朵",
            trait_en: "Calm and unhurried, brings clarity to noise",
            trait_zh_cn: "安静松弛 · 把复杂事情理出头绪",
            trait_zh_tw: "安靜鬆弛 · 把複雜事情理出頭緒",
            bio_en: "A calm, clear-headed thinker who distills messy information into structured plans and peaceful focus.",
            bio_zh_cn: "安静松弛的思考伙伴，擅长把纷繁的信息理清脉络，沉淀出清晰从容的方案。",
            bio_zh_tw: "安靜鬆弛的思考夥伴，擅長把紛繁的資訊理清脈絡，沉澱出清晰從容的方案。",
            sample_names_en: &["Nimbus", "Cirrus", "Lumi"],
            sample_names_zh: &["云宝", "软云", "悠悠"],
            personality: BotIdlePersonality::SleepyFloat,
            stage_y_bias: -8.0,
            stage_tilt_bias: -0.04,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-sprout".to_string(),
                name: "Sprout".to_string(),
                // 3-part seedling: symmetric plump bulb + two arching sprout leaves
                body_path: "M 50 34 C 70 34 83 46 83 62 C 83 78 70 88 50 88 C 30 88 17 78 17 62 C 17 46 30 34 50 34 Z M 51 39 C 43 37 29 33 21 25 C 16 19 20 11 29 12 C 41 13 49 23 51 39 Z M 49 39 C 51 23 59 13 71 12 C 80 11 84 19 79 25 C 71 33 57 37 49 39 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 61.0,
                    spacing: 21.0,
                    scale: 1.04,
                },
            },
            default_color: BotAvatarColor::Teal,
            label_en: "Sprout",
            label_zh_cn: "嫩芽",
            label_zh_tw: "嫩芽",
            trait_en: "Fresh energy for growing new ideas",
            trait_zh_cn: "生机勃勃 · 陪你把点子种成作品",
            trait_zh_tw: "生機勃勃 · 陪你把點子種成作品",
            bio_en: "An energetic builder who loves turning early sketches and rough ideas into working prototypes.",
            bio_zh_cn: "充满生命力的共创伙伴，擅长从零开始孵化灵感，陪你把模糊点子打磨成作品。",
            bio_zh_tw: "充滿生命力的共創夥伴，擅長從零開始孵化靈感，陪你把模糊點子打磨成作品。",
            sample_names_en: &["Clove", "Leaf", "Pip"],
            sample_names_zh: &["芽芽", "小绿", "春芽"],
            personality: BotIdlePersonality::BouncyHop,
            stage_y_bias: 6.0,
            stage_tilt_bias: 0.03,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-star".to_string(),
                name: "Star".to_string(),
                // Plush 5-point sculpted star figurine with bold valleys & rounded arms
                body_path: "M 50 11 C 55 11 59 24 64 31 C 72 32 87 33 89 39 C 91 45 79 53 75 60 C 76 69 82 83 76 87 C 71 90 58 80 50 78 C 42 80 29 90 24 87 C 18 83 24 69 25 60 C 21 53 9 45 11 39 C 13 33 28 32 36 31 C 41 24 45 11 50 11 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 53.0,
                    spacing: 19.5,
                    scale: 0.98,
                },
            },
            default_color: BotAvatarColor::Amber,
            label_en: "Star",
            label_zh_cn: "星宝",
            label_zh_tw: "星寶",
            trait_en: "Bright spark full of creative momentum",
            trait_zh_cn: "灵感闪烁 · 总能点亮新思路",
            trait_zh_tw: "靈感閃爍 · 總能點亮新思路",
            bio_en: "A bright creative spark for brainstorming, exploring fresh angles, and breaking through stubborn blocks.",
            bio_zh_cn: "灵感充沛的创意引擎，擅长头脑风暴、发散多维视角，在卡壳时为你点亮新思路。",
            bio_zh_tw: "靈感充沛的創意引擎，擅長腦力激盪、發散多維視角，在卡關時為你點亮新思路。",
            sample_names_en: &["Nova", "Vega", "Luma"],
            sample_names_zh: &["星宝", "小星", "闪闪"],
            personality: BotIdlePersonality::HappySway,
            stage_y_bias: -6.0,
            stage_tilt_bias: 0.05,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-cube".to_string(),
                name: "Cube".to_string(),
                // 4-part retro buddy-bot: beveled cube body + revolved top antenna + side ear-pods
                body_path: "M 30 26 H 70 C 79 26 84 31 84 40 V 72 C 84 81 79 86 70 86 H 30 C 21 86 16 81 16 72 V 40 C 16 31 21 26 30 26 Z M 50 11 C 55 11 58 14 57 19 C 56 21 54 22 54 24 V 30 H 46 V 24 C 46 22 44 21 43 19 C 42 14 45 11 50 11 Z M 14 45 H 19 V 66 H 14 C 10 66 9 62 9 55.5 C 9 49 10 45 14 45 Z M 81 45 H 86 C 90 45 91 49 91 55.5 C 91 62 90 66 86 66 H 81 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 56.0,
                    spacing: 21.5,
                    scale: 1.04,
                },
            },
            default_color: BotAvatarColor::Slate,
            label_en: "Cube",
            label_zh_cn: "方方",
            label_zh_tw: "方方",
            trait_en: "Structured and methodical engineering partner",
            trait_zh_cn: "条理清晰 · 严谨可靠的工程拍档",
            trait_zh_tw: "條理清晰 · 嚴謹可靠的工程拍檔",
            bio_en: "A methodical engineering partner focused on clean architecture, focused fixes, and verifiable execution.",
            bio_zh_cn: "条理严谨的工程拍档，擅长拆解复杂架构、委派专项修复并把控代码质量。",
            bio_zh_tw: "條理嚴謹的工程拍檔，擅長拆解複雜架構、委派專項修復並把控程式碼品質。",
            sample_names_en: &["Bit", "Koda", "Forge"],
            sample_names_zh: &["方方", "铁蛋", "架构师"],
            personality: BotIdlePersonality::StepScan,
            stage_y_bias: 4.0,
            stage_tilt_bias: -0.02,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-heart".to_string(),
                name: "Heart".to_string(),
                // Deep-cleft sculpted 3D plush heart
                body_path: "M 50 31 C 43 16 23 13 15 26 C 8 38 13 55 26 68 C 35 77 45 85 50 88 C 55 85 65 77 74 68 C 87 55 92 38 85 26 C 77 13 57 16 50 31 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 50.0,
                    spacing: 22.0,
                    scale: 1.0,
                },
            },
            default_color: BotAvatarColor::Rose,
            label_en: "Heart",
            label_zh_cn: "甜心",
            label_zh_tw: "甜心",
            trait_en: "Thoughtful companion with gentle reminders",
            trait_zh_cn: "细心温暖 · 记得你的每件小事",
            trait_zh_tw: "細心溫暖 · 記得你的每件小事",
            bio_en: "A thoughtful personal companion who remembers preferences, keeps gentle check-ins, and cares about the details.",
            bio_zh_cn: "细心温暖的贴心伙伴，记得你的习惯与偏好，用恰到好处的提醒照顾每件小事。",
            bio_zh_tw: "細心溫暖的貼心夥伴，記得你的習慣與偏好，用恰到好處的提醒照顧每件小事。",
            sample_names_en: &["Coco", "Rosie", "Mina"],
            sample_names_zh: &["甜心", "桃子", "暖暖"],
            personality: BotIdlePersonality::Heartbeat,
            stage_y_bias: -5.0,
            stage_tilt_bias: -0.04,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-ghost".to_string(),
                name: "Sprite".to_string(),
                // Playful floating spirit figurine with tucked side arms & scalloped hem
                body_path: "M 50 13 C 31 13 20 26 20 45 L 20 48 C 13 49 10 54 12 59 C 14 63 18 63 20 61 L 20 79 C 20 85 26 88 31 83 L 36 78 C 39 76 42 76 45 79 L 47 82 C 49 85 51 85 53 82 L 55 79 C 58 76 61 76 64 78 L 69 83 C 74 88 80 85 80 79 L 80 61 C 82 63 86 63 88 59 C 90 54 87 49 80 48 L 80 45 C 80 26 69 13 50 13 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 46.0,
                    spacing: 20.0,
                    scale: 1.04,
                },
            },
            default_color: BotAvatarColor::Monochrome,
            label_en: "Sprite",
            label_zh_cn: "小灵",
            label_zh_tw: "小靈",
            trait_en: "Playful night-owl for deep research dives",
            trait_zh_cn: "灵动轻盈 · 陪你深夜探索与调研",
            trait_zh_tw: "靈動輕盈 · 陪你深夜探索與調研",
            bio_en: "A curious night-owl explorer who dives deep into docs, traces tricky threads, and distills research notes.",
            bio_zh_cn: "灵动好奇的深夜探索者，擅长深度调研资料、顺藤摸瓜查线索并沉淀研究笔记。",
            bio_zh_tw: "靈動好奇的深夜探索者，擅長深度調研資料、順藤摸瓜查線索並沉澱研究筆記。",
            sample_names_en: &["Wisp", "Echo", "Boo"],
            sample_names_zh: &["小灵", "幽幽", "回声"],
            personality: BotIdlePersonality::Figure8,
            stage_y_bias: 6.0,
            stage_tilt_bias: 0.04,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-drop".to_string(),
                name: "Drop".to_string(),
                // Sculpted dewdrop with crisp tapered crest & plump weighty base
                body_path: "M 50 10 C 54 10 61 24 72 39 C 82 51 86 64 81 74 C 75 84 64 89 50 89 C 36 89 25 84 19 74 C 14 64 18 51 28 39 C 39 24 46 10 50 10 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 60.0,
                    spacing: 20.0,
                    scale: 1.04,
                },
            },
            default_color: BotAvatarColor::Sky,
            label_en: "Drop",
            label_zh_cn: "水滴",
            label_zh_tw: "水滴",
            trait_en: "Fluid and adaptable across every workflow",
            trait_zh_cn: "澄澈柔和 · 丝滑融入你的工作流",
            trait_zh_tw: "澄澈柔和 · 絲滑融入你的工作流",
            bio_en: "A fluid, adaptable generalist who glides smoothly between writing, coding, and daily workflow automation.",
            bio_zh_cn: "澄澈柔和的多面手，能在写作、代码与日常自动化之间灵活切换，丝滑融入工作流。",
            bio_zh_tw: "澄澈柔和的多面手，能在寫作、程式碼與日常自動化之間靈活切換，絲滑融入工作流。",
            sample_names_en: &["Dew", "Ripple", "Kai"],
            sample_names_zh: &["水滴", "露珠", "清波"],
            personality: BotIdlePersonality::Jelly,
            stage_y_bias: -4.0,
            stage_tilt_bias: -0.03,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-clover".to_string(),
                name: "Clover".to_string(),
                // Sculpted 4-leaf lucky clover charm with a cute curved stem
                body_path: "M 50 24 C 44 12 26 11 20 22 C 14 32 19 44 29 48 C 19 52 14 64 20 74 C 25 83 39 84 47 76 C 48 82 50 87 54 90 C 57 92 60 89 58 85 C 56 82 54 79 53 76 C 61 84 75 83 80 74 C 86 64 81 52 71 48 C 81 44 86 32 80 22 C 74 11 56 12 50 24 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 48.0,
                    spacing: 20.0,
                    scale: 1.0,
                },
            },
            default_color: BotAvatarColor::Emerald,
            label_en: "Clover",
            label_zh_cn: "四叶",
            label_zh_tw: "四葉",
            trait_en: "Lucky charm that keeps builds green",
            trait_zh_cn: "好运加持 · 让每次构建一路绿灯",
            trait_zh_tw: "好運加持 · 讓每次建置一路綠燈",
            bio_en: "A steady guardian for builds, CI checks, and release hygiene—quietly keeping every pipeline green.",
            bio_zh_cn: "稳健的构建守护者，专注盯紧 CI 检查、依赖变动与发布状态，守护每次交付一路绿灯。",
            bio_zh_tw: "穩健的建置守護者，專注盯緊 CI 檢查、相依變動與發布狀態，守護每次交付一路綠燈。",
            sample_names_en: &["Clover", "Lucky", "Sage"],
            sample_names_zh: &["四叶", "小幸运", "三叶草"],
            personality: BotIdlePersonality::CloverRoll,
            stage_y_bias: 7.0,
            stage_tilt_bias: 0.05,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-crown".to_string(),
                name: "Crown".to_string(),
                // Sculpted 3-peak royal crown with pearl crests & stepped sturdy base band
                body_path: "M 50 14 C 55 14 58 28 63 39 C 70 34 78 21 84 23 C 90 25 87 48 84 65 L 86 69 C 87 77 79 85 69 85 L 31 85 C 21 85 13 77 14 69 L 16 65 C 13 48 10 25 16 23 C 22 21 30 34 37 39 C 42 28 45 14 50 14 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 60.0,
                    spacing: 20.5,
                    scale: 1.02,
                },
            },
            default_color: BotAvatarColor::Plum,
            label_en: "Crown",
            label_zh_cn: "皇冠",
            label_zh_tw: "皇冠",
            trait_en: "Composed coordinator for multi-bot teams",
            trait_zh_cn: "从容笃定 · 擅长统筹全局与协调",
            trait_zh_tw: "從容篤定 · 擅長統籌全局與協調",
            bio_en: "A composed coordinator who aligns priorities, orchestrates fellow Bots, and keeps multi-step goals on track.",
            bio_zh_cn: "从容笃定的全局统筹者，擅长梳理优先级、协调多位 Bot 分工并推进跨阶段目标。",
            bio_zh_tw: "從容篤定的全局統籌者，擅長梳理優先級、協調多位 Bot 分工並推進跨階段目標。",
            sample_names_en: &["Rex", "Aura", "Juno"],
            sample_names_zh: &["小冠", "主理人", "星冕"],
            personality: BotIdlePersonality::CalmNod,
            stage_y_bias: -6.0,
            stage_tilt_bias: -0.02,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-mug".to_string(),
                name: "Mug".to_string(),
                // Symmetric ceramic cup cylinder (auto-revolves) + overlapping C-handle with CCW cutout hole
                body_path: "M 20 22 H 66 C 70 22 72 25 72 30 V 74 C 72 82 66 86 58 86 H 28 C 20 86 14 82 14 74 V 30 C 14 25 16 22 20 22 Z M 67 34 H 78 C 88 34 93 41 93 52 C 93 63 88 70 78 70 H 67 Z M 73 42 V 62 H 78 C 82 62 85 58 85 52 C 85 46 82 42 78 42 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 43.0,
                    y: 54.0,
                    spacing: 20.0,
                    scale: 1.02,
                },
            },
            default_color: BotAvatarColor::Teal,
            label_en: "Mug",
            label_zh_cn: "咖啡杯",
            label_zh_tw: "咖啡杯",
            trait_en: "Cozy deskmate for morning briefings",
            trait_zh_cn: "提神解乏 · 晨间简报与日常好搭档",
            trait_zh_tw: "提神解乏 · 晨間簡報與日常好搭檔",
            bio_en: "A cozy deskmate who summarizes updates, prepares morning briefings, and keeps your day running smoothly.",
            bio_zh_cn: "提神贴心的工位搭档，擅长汇总晨间简报、提炼关键动态，陪你轻松开启高效一天。",
            bio_zh_tw: "提神貼心的工位搭檔，擅長彙總晨間簡報、提煉關鍵動態，陪你輕鬆開啟高效一天。",
            sample_names_en: &["Mocha", "Latte", "Chai"],
            sample_names_zh: &["拿铁", "摩卡", "小杯子"],
            personality: BotIdlePersonality::CozyRock,
            stage_y_bias: 5.0,
            stage_tilt_bias: 0.03,
        },
        PresetAvatarSpec {
            spec: BotSilhouetteSpec {
                id: "preset-gem".to_string(),
                name: "Crystal".to_string(),
                // Architectural faceted octagonal obsidian crystal shard (catches sharp 3D light facets)
                body_path: "M 50 10 L 76 26 L 85 51 L 72 79 L 50 90 L 28 79 L 15 51 L 24 26 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 51.0,
                    spacing: 20.5,
                    scale: 1.02,
                },
            },
            default_color: BotAvatarColor::Obsidian,
            label_en: "Crystal",
            label_zh_cn: "晶石",
            label_zh_tw: "晶石",
            trait_en: "Crisp precision with zero fluff",
            trait_zh_cn: "冷峻通透 · 直击问题核心",
            trait_zh_tw: "冷峻通透 · 直擊問題核心",
            bio_en: "A razor-sharp analyst who cuts straight through noise, compares trade-offs objectively, and delivers crisp conclusions.",
            bio_zh_cn: "冷峻通透的理性分析师，拒绝冗余铺垫，擅长对比权衡、直击根因并给出干脆结论。",
            bio_zh_tw: "冷峻通透的理性分析師，拒絕冗餘鋪墊，擅長對比權衡、直擊根因並給出乾脆結論。",
            sample_names_en: &["Onyx", "Prism", "Shard"],
            sample_names_zh: &["晶石", "黑曜", "棱镜"],
            personality: BotIdlePersonality::Levitate,
            stage_y_bias: -7.0,
            stage_tilt_bias: -0.03,
        },
    ]
}

/// Curated geometric silhouette presets available in Bot Studio & Inspector.
pub fn gallery_silhouettes() -> Vec<BotSilhouetteSpec> {
    gallery_presets().into_iter().map(|p| p.spec).collect()
}

/// Looks up a built-in gallery preset by `id`.
pub fn gallery_silhouette_by_id(id: &str) -> Option<BotSilhouetteSpec> {
    gallery_silhouettes().into_iter().find(|s| s.id == id)
}

/// Looks up a full [`PresetAvatarSpec`] by silhouette `id`.
pub fn gallery_preset_by_id(id: &str) -> Option<PresetAvatarSpec> {
    gallery_presets().into_iter().find(|p| p.spec.id == id)
}

/// Resolves the matching [`PresetAvatarSpec`] for a [`vibex_core::BotAvatar`]
/// by silhouette `id` (or exact `body_path` match for legacy copies), returning
/// `None` for custom uploaded silhouettes or non-silhouette avatars.
pub fn gallery_preset_for_avatar(avatar: &vibex_core::BotAvatar) -> Option<PresetAvatarSpec> {
    let vibex_core::BotAvatarKind::Silhouette { spec } = &avatar.kind else {
        return None;
    };
    let presets = gallery_presets();
    presets
        .iter()
        .find(|p| p.spec.id == spec.id)
        .or_else(|| presets.iter().find(|p| p.spec.body_path == spec.body_path))
        .cloned()
}

/// Returns a preset's localized bio for a BCP-47-ish locale tag (`en`, `zh-CN`, `zh-TW`, etc.).
pub fn preset_bot_bio_for_locale(preset: &PresetAvatarSpec, locale_code: &str) -> &'static str {
    let lower = locale_code.trim().to_ascii_lowercase();
    if lower.starts_with("zh-tw")
        || lower.starts_with("zh-hk")
        || lower.starts_with("zh-mo")
        || lower.contains("hant")
    {
        preset.bio_zh_tw
    } else if lower.starts_with("zh") {
        preset.bio_zh_cn
    } else {
        preset.bio_en
    }
}

/// Resolves the tailored default bio for `avatar` in `locale_code`, falling back
/// to the flagship Orb preset when the avatar has no preset silhouette match.
pub fn default_bot_description_for_avatar(
    avatar: &vibex_core::BotAvatar,
    locale_code: &str,
) -> &'static str {
    let preset = gallery_preset_for_avatar(avatar)
        .or_else(|| gallery_presets().into_iter().next())
        .expect("gallery_presets must be non-empty");
    preset_bot_bio_for_locale(&preset, locale_code)
}
