//! Silhouette specification schema, strict geometry validation, and built-in
//! procedural avatar silhouettes (all 6 mascot species + geometric gallery).

use serde::{Deserialize, Serialize};
use vibex_core::{BotAvatarColor, BotMascotSpecies, BotSilhouetteEyes, BotSilhouetteSpec};

use super::motion::BotIdlePersonality;

pub use vibex_core::bot::silhouette::{
    AVATAR_VIEWBOX_SIZE, BASE_EYE_RADIUS, MIN_EYE_EDGE_CLEARANCE, ValidatedSilhouette,
    validate_silhouette,
};

/// Curated preset avatar entry pairing a clean silhouette with a signature color,
/// ambient personality, localized labels/traits, and starter nickname suggestions.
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
    pub sample_names_en: &'static [&'static str],
    pub sample_names_zh: &'static [&'static str],
    pub personality: BotIdlePersonality,
    /// Subtle vertical stagger (in logical pixels) on the adoption parade stage.
    pub stage_y_bias: f32,
    /// Subtle resting tilt bias (radians) on the adoption parade stage.
    pub stage_tilt_bias: f32,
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

/// Built-in mascot silhouette for each `BotMascotSpecies`.
///
/// Every silhouette is authored as a single smooth, bold closed contour in
/// the `0 0 100 100` viewBox so the 3D height-field engine inflates it into
/// a clean, tactile volumetric character.
pub fn mascot_silhouette(species: BotMascotSpecies) -> BotSilhouetteSpec {
    match species {
        BotMascotSpecies::Fox => BotSilhouetteSpec {
            id: "mascot-fox".to_string(),
            name: "Fox".to_string(),
            // Soft triangular fox ears flowing smoothly into a wide friendly cheek oval
            body_path: "M 50 25 C 42 25 36 25 31 15 C 27 8 19 9 18 18 C 17 27 16 34 14 42 C 11 52 13 64 21 74 C 29 83 39 87 50 87 C 61 87 71 83 79 74 C 87 64 89 52 86 42 C 84 34 83 27 82 18 C 81 9 73 8 69 15 C 64 25 58 25 50 25 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 55.0,
                spacing: 23.0,
                scale: 1.04,
            },
        },
        BotMascotSpecies::Cat => BotSilhouetteSpec {
            id: "mascot-cat".to_string(),
            name: "Cat".to_string(),
            // Plush mochi head with two compact rounded cat ears
            body_path: "M 50 24 C 42 24 37 25 32 16 C 28 10 20 11 19 20 C 18 28 17 34 15 41 C 12 50 12 62 17 72 C 23 82 35 87 50 87 C 65 87 77 82 83 72 C 88 62 88 50 85 41 C 83 34 82 28 81 20 C 80 11 72 10 68 16 C 63 25 58 24 50 24 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 55.0,
                spacing: 23.0,
                scale: 1.05,
            },
        },
        BotMascotSpecies::Bear => BotSilhouetteSpec {
            id: "mascot-bear".to_string(),
            name: "Bear".to_string(),
            // Plump teddy head with smooth wide round ears
            body_path: "M 50 23 C 44 23 39 24 34 26 C 32 16 24 11 17 15 C 11 19 10 28 15 36 C 14 44 13 55 17 66 C 22 79 34 87 50 87 C 66 87 78 79 83 66 C 87 55 86 44 85 36 C 90 28 89 19 83 15 C 76 11 68 16 66 26 C 61 24 56 23 50 23 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 55.0,
                spacing: 22.0,
                scale: 1.02,
            },
        },
        BotMascotSpecies::Otter => BotSilhouetteSpec {
            id: "mascot-otter".to_string(),
            name: "Otter".to_string(),
            // Broad friendly pebble body with low rounded side ears
            body_path: "M 50 19 C 36 19 25 25 19 35 C 12 36 9 43 12 50 C 12 55 12 58 13 62 C 16 77 30 86 50 86 C 70 86 84 77 87 62 C 88 58 88 55 88 50 C 91 43 88 36 81 35 C 75 25 64 19 50 19 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 53.0,
                spacing: 23.0,
                scale: 1.02,
            },
        },
        BotMascotSpecies::Owl => BotSilhouetteSpec {
            id: "mascot-owl".to_string(),
            name: "Owl".to_string(),
            // Smooth ovoid owl with gentle curved feather tufts
            body_path: "M 50 22 C 42 22 36 21 26 14 C 20 10 16 15 18 24 C 19 29 17 34 15 41 C 12 51 13 64 19 74 C 26 84 37 88 50 88 C 63 88 74 84 81 74 C 87 64 88 51 85 41 C 83 34 81 29 82 24 C 84 15 80 10 74 14 C 64 21 58 22 50 22 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 50.0,
                spacing: 24.0,
                scale: 1.08,
            },
        },
        BotMascotSpecies::Robot => BotSilhouetteSpec {
            id: "mascot-robot".to_string(),
            name: "Robot".to_string(),
            // Minimalist rounded squircle with a clean centered top nub
            body_path: "M 50 13 C 44 13 41 16 41 21 L 41 23 L 31 23 C 20 23 14 29 14 40 L 14 68 C 14 79 20 85 31 85 L 69 85 C 80 85 86 79 86 68 L 86 40 C 86 29 80 23 69 23 L 59 23 L 59 21 C 59 16 56 13 50 13 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 54.0,
                spacing: 23.0,
                scale: 1.04,
            },
        },
    }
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
                // Clean pure circle silhouette
                body_path: "M 50 14 C 70 14 86 30 86 50 C 86 70 70 86 50 86 C 30 86 14 70 14 50 C 14 30 30 14 50 14 Z".to_string(),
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
                // Plump horizontal pill / capsule
                body_path: "M 36 24 L 64 24 C 78 24 89 35 89 50 C 89 65 78 76 64 76 L 36 76 C 22 76 11 65 11 50 C 11 35 22 24 36 24 Z".to_string(),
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
                // Sitting cat with pointed ears, plush round cheeks & curled right tail
                body_path: "M 46 22 C 41 22 37 22 34 22 C 29 16 24 10 20 11 C 16 12 15 20 16 29 C 11 36 10 46 15 54 C 18 58 21 60 23 61 C 20 68 19 77 22 83 C 25 87 33 88 46 88 C 59 88 66 87 69 83 C 78 82 86 76 88 66 C 89 59 86 54 82 55 C 78 56 78 61 78 66 C 77 70 74 72 71 72 C 71 67 70 63 69 61 C 71 60 74 58 77 54 C 82 46 81 36 76 29 C 77 20 76 12 72 11 C 68 10 63 16 58 22 C 55 22 51 22 46 22 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 46.0,
                    y: 46.0,
                    spacing: 19.0,
                    scale: 1.02,
                },
            },
            default_color: BotAvatarColor::Amber,
            label_en: "Kitty",
            label_zh_cn: "小猫",
            label_zh_tw: "小貓",
            trait_en: "Curious and sharp-eyed, catches every detail",
            trait_zh_cn: "好奇敏锐 · 擅于发现细微之处",
            trait_zh_tw: "好奇敏銳 · 擅於發現細微之處",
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
                // Sitting puppy with soft floppy ears & playful wagging right tail
                body_path: "M 46 16 C 34 16 25 20 20 27 C 14 35 10 45 11 54 C 12 60 18 61 22 56 C 23 54 24 52 24 51 C 25 56 26 59 27 61 C 23 68 22 77 24 83 C 27 87 35 88 46 88 C 57 88 64 87 67 83 C 76 82 84 77 87 69 C 89 64 85 59 81 62 C 78 64 77 69 70 71 C 70 67 69 63 65 61 C 66 59 67 56 68 51 C 68 52 69 54 70 56 C 74 61 80 60 81 54 C 82 45 78 35 72 27 C 67 20 58 16 46 16 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 46.0,
                    y: 44.0,
                    spacing: 19.0,
                    scale: 1.02,
                },
            },
            default_color: BotAvatarColor::Coral,
            label_en: "Puppy",
            label_zh_cn: "小狗",
            label_zh_tw: "小狗",
            trait_en: "Loyal and cheerful, loves tackling tasks together",
            trait_zh_cn: "热情靠谱 · 永远元气满满地回应你",
            trait_zh_tw: "熱情靠譜 · 永遠元氣滿滿地回應你",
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
                // Billowing sculpted 3-puff cumulus cloud with plush grounded base
                body_path: "M 26 81 L 74 81 C 85 81 91 73 91 63 C 91 53 84 46 76 45 C 76 37 71 31 64 31 C 61 21 53 16 44 18 C 34 19 27 28 26 39 C 16 41 9 50 9 62 C 9 73 16 81 26 81 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 57.0,
                    spacing: 22.0,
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
                // Plump seedling bulb crowned with two bold, arching twin sprout leaves
                body_path: "M 46 30 C 44 20 35 12 24 14 C 18 15 19 23 27 27 C 33 30 39 31 43 32 C 26 36 16 47 16 62 C 16 78 30 88 50 88 C 70 88 84 78 84 62 C 84 47 74 36 57 32 C 61 31 67 30 73 27 C 81 23 82 15 76 14 C 65 12 56 20 54 30 C 52 30 48 30 46 30 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 60.0,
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
                // Chunky retro buddy-bot cube with rounded top antenna & side ear-pods
                body_path: "M 50 11 C 44 11 41 15 43 20 L 45 23 L 45 25 L 30 25 C 20 25 16 31 16 40 L 16 45 C 11 46 9 49 9 55 C 9 61 11 64 16 65 L 16 71 C 16 80 21 86 30 86 L 70 86 C 79 86 84 80 84 71 L 84 65 C 89 64 91 61 91 55 C 91 49 89 46 84 45 L 84 40 C 84 31 80 25 70 25 L 55 25 L 55 23 L 57 20 C 59 15 56 11 50 11 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 50.0,
                    y: 55.0,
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
            default_color: BotAvatarColor::Indigo,
            label_en: "Sprite",
            label_zh_cn: "小灵",
            label_zh_tw: "小靈",
            trait_en: "Playful night-owl for deep research dives",
            trait_zh_cn: "灵动轻盈 · 陪你深夜探索与调研",
            trait_zh_tw: "靈動輕盈 · 陪你深夜探索與調研",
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
                // Outer mug + handle (CW in screen Y-down), inner handle cutout (CCW) for a true 3D hole
                body_path: "M 22 24 L 64 24 C 69 24 72 27 72 32 L 72 36 L 78 36 C 87 36 92 42 92 52 C 92 62 87 68 78 68 L 72 68 L 72 74 C 72 81 67 86 60 86 L 26 86 C 19 86 14 81 14 74 L 14 32 C 14 27 17 24 22 24 Z M 72 44 L 72 60 L 77 60 C 81 60 84 57 84 52 C 84 47 81 44 77 44 Z".to_string(),
                eyes: BotSilhouetteEyes {
                    x: 43.0,
                    y: 55.0,
                    spacing: 20.0,
                    scale: 1.0,
                },
            },
            default_color: BotAvatarColor::Teal,
            label_en: "Mug",
            label_zh_cn: "咖啡杯",
            label_zh_tw: "咖啡杯",
            trait_en: "Cozy deskmate for morning briefings",
            trait_zh_cn: "提神解乏 · 晨间简报与日常好搭档",
            trait_zh_tw: "提神解乏 · 晨間簡報與日常好搭檔",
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
