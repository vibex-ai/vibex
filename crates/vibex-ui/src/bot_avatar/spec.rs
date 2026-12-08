//! Silhouette specification schema, strict geometry validation, and built-in
//! procedural avatar silhouettes (all 6 mascot species + geometric gallery).

use serde::{Deserialize, Serialize};
use vibex_core::{BotMascotSpecies, BotSilhouetteEyes, BotSilhouetteSpec};

use super::path::{
    Bounds2D, Pt, edge_distance, is_inside_nonzero, parse_svg_path_to_polygons, polygons_bounds,
    signed_area,
};

/// Normalized avatar viewBox width & height.
pub const AVATAR_VIEWBOX_SIZE: f32 = 100.0;
/// Base eye circle half-width at `scale = 1.0`.
pub const BASE_EYE_RADIUS: f32 = 4.2;
/// Minimum required distance from each eye center to the silhouette boundary.
pub const MIN_EYE_EDGE_CLEARANCE: f32 = 4.5;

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

/// Result of validating a `BotSilhouetteSpec`.
#[derive(Debug, Clone)]
pub struct ValidatedSilhouette {
    pub spec: BotSilhouetteSpec,
    pub polygons: Vec<Vec<Pt>>,
    pub bounds: Bounds2D,
    pub net_area: f32,
}

/// Validates silhouette metadata, SVG path geometry, bounds, and eye clearance.
pub fn validate_silhouette(spec: &BotSilhouetteSpec) -> Result<ValidatedSilhouette, Vec<String>> {
    let mut errors = Vec::new();

    let id = spec.id.trim();
    if id.is_empty() || id.len() > 64 {
        errors.push("Silhouette id must be 1..=64 characters.".to_string());
    } else if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        errors.push("Silhouette id must use lowercase letters, digits, '-' or '_'.".to_string());
    }

    let name = spec.name.trim();
    if name.is_empty() || name.len() > 64 {
        errors.push("Silhouette name must be 1..=64 characters.".to_string());
    }

    let eyes = spec.eyes;
    if !eyes.x.is_finite()
        || !eyes.y.is_finite()
        || !eyes.spacing.is_finite()
        || !eyes.scale.is_finite()
    {
        errors.push("Eye coordinates, spacing, and scale must be finite numbers.".to_string());
    }
    if !(4.0..=52.0).contains(&eyes.spacing) {
        errors.push(format!(
            "Eye spacing ({:.1}) must be within 4..=52.",
            eyes.spacing
        ));
    }
    if !(0.4..=2.2).contains(&eyes.scale) {
        errors.push(format!(
            "Eye scale ({:.2}) must be within 0.4..=2.2.",
            eyes.scale
        ));
    }

    let polygons = match parse_svg_path_to_polygons(&spec.body_path) {
        Ok(polys) => polys,
        Err(err) => {
            errors.push(err);
            return Err(errors);
        }
    };

    let bounds = polygons_bounds(&polygons);
    if !bounds.is_valid() {
        errors.push("Silhouette path has invalid bounds.".to_string());
        return Err(errors);
    }

    if bounds.min_x < -4.0
        || bounds.min_y < -4.0
        || bounds.max_x > AVATAR_VIEWBOX_SIZE + 4.0
        || bounds.max_y > AVATAR_VIEWBOX_SIZE + 4.0
    {
        errors.push(format!(
            "Silhouette bounds ({:.1},{:.1})..({:.1},{:.1}) exceed the 0..100 viewBox.",
            bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y
        ));
    }

    if bounds.width() < 20.0 || bounds.height() < 20.0 {
        errors.push("Silhouette is too small (minimum width and height is 20 units).".to_string());
    }

    // Net area via positive outer loops minus opposite-wound interior holes.
    let net_area: f32 = polygons.iter().map(|p| signed_area(p)).sum();
    if net_area.abs() < 250.0 {
        errors.push("Silhouette enclosed area is too small.".to_string());
    }

    // Verify both eyes sit cleanly inside the silhouette with safe edge clearance.
    let half_sep = eyes.spacing * 0.5;
    let left_eye = [eyes.x - half_sep, eyes.y];
    let right_eye = [eyes.x + half_sep, eyes.y];
    let required_clearance = (BASE_EYE_RADIUS * eyes.scale * 0.85).max(MIN_EYE_EDGE_CLEARANCE);

    for (label, pt) in [("left", left_eye), ("right", right_eye)] {
        if !is_inside_nonzero(&polygons, pt[0], pt[1]) {
            errors.push(format!(
                "The {label} eye ({:.1}, {:.1}) lies outside the silhouette body.",
                pt[0], pt[1]
            ));
        } else {
            let clearance = edge_distance(&polygons, pt[0], pt[1]);
            if clearance < required_clearance {
                errors.push(format!(
                    "The {label} eye ({:.1}, {:.1}) is too close to the outline ({clearance:.1} < {required_clearance:.1}).",
                    pt[0], pt[1]
                ));
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ValidatedSilhouette {
        spec: BotSilhouetteSpec {
            id: id.to_string(),
            name: name.to_string(),
            body_path: spec.body_path.trim().to_string(),
            eyes,
        },
        polygons,
        bounds,
        net_area: net_area.abs(),
    })
}

/// Built-in mascot silhouette for each `BotMascotSpecies`.
///
/// Every silhouette is authored as a single crisp closed monochrome contour in
/// the `0 0 100 100` viewBox so the 3D height-field engine can inflate it into
/// a tactile volumetric character.
pub fn mascot_silhouette(species: BotMascotSpecies) -> BotSilhouetteSpec {
    match species {
        BotMascotSpecies::Fox => BotSilhouetteSpec {
            id: "mascot-fox".to_string(),
            name: "Fox".to_string(),
            // Pointed fox ears, sculpted cheek tufts, gently tapered chin
            body_path: "M 50 28 C 43 28 38 29 33 21 L 21 10 C 17 7 13 10 14 16 L 18 37 C 13 44 10 52 12 61 C 15 73 30 85 50 88 C 70 85 85 73 88 61 C 90 52 87 44 82 37 L 86 16 C 87 10 83 7 79 10 L 67 21 C 62 29 57 28 50 28 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 56.0,
                spacing: 24.0,
                scale: 1.0,
            },
        },
        BotMascotSpecies::Cat => BotSilhouetteSpec {
            id: "mascot-cat".to_string(),
            name: "Cat".to_string(),
            // Compact perky triangular cat ears and plush rounded head
            body_path: "M 50 27 C 43 27 38 28 33 22 L 24 12 C 20 8 15 11 16 17 L 19 36 C 14 43 12 52 14 62 C 17 76 31 86 50 86 C 69 86 83 76 86 62 C 88 52 86 43 81 36 L 84 17 C 85 11 80 8 76 12 L 67 22 C 62 28 57 27 50 27 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 56.0,
                spacing: 23.0,
                scale: 1.02,
            },
        },
        BotMascotSpecies::Bear => BotSilhouetteSpec {
            id: "mascot-bear".to_string(),
            name: "Bear".to_string(),
            // Round teddy ears blending smoothly into a sturdy rounded head
            body_path: "M 50 24 C 44 24 39 25 35 27 C 33 17 25 11 18 14 C 11 17 9 27 14 35 C 16 38 16 41 14 46 C 11 54 12 64 18 73 C 25 83 37 88 50 88 C 63 88 75 83 82 73 C 88 64 89 54 86 46 C 84 41 84 38 86 35 C 91 27 89 17 82 14 C 75 11 67 17 65 27 C 61 25 56 24 50 24 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 55.0,
                spacing: 22.0,
                scale: 1.0,
            },
        },
        BotMascotSpecies::Otter => BotSilhouetteSpec {
            id: "mascot-otter".to_string(),
            name: "Otter".to_string(),
            // Low wide side-set otter ears and broad friendly pebble contour
            body_path: "M 50 20 C 37 20 26 25 20 34 C 12 34 8 41 11 48 C 12 51 12 54 12 59 C 12 75 28 86 50 86 C 72 86 88 75 88 59 C 88 54 88 51 89 48 C 92 41 88 34 80 34 C 74 25 63 20 50 20 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 52.0,
                spacing: 24.0,
                scale: 1.0,
            },
        },
        BotMascotSpecies::Owl => BotSilhouetteSpec {
            id: "mascot-owl".to_string(),
            name: "Owl".to_string(),
            // Horned feather tufts with an ovoid perched owl body
            body_path: "M 50 23 C 42 23 36 22 25 13 C 20 9 16 14 19 23 C 20 27 19 32 16 39 C 12 49 12 62 18 73 C 25 84 36 89 50 89 C 64 89 75 84 82 73 C 88 62 88 49 84 39 C 81 32 80 27 81 23 C 84 14 80 9 75 13 C 64 22 58 23 50 23 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 49.0,
                spacing: 24.0,
                scale: 1.08,
            },
        },
        BotMascotSpecies::Robot => BotSilhouetteSpec {
            id: "mascot-robot".to_string(),
            name: "Robot".to_string(),
            // Rounded square visor head with centered antenna nub and side ear bolts
            body_path: "M 50 10 C 46 10 43 13 43 17 C 43 19 44 21 46 22 L 46 27 L 28 27 C 21 27 17 31 17 38 L 17 44 L 13 44 C 10 44 9 46 9 49 L 9 60 C 9 63 10 65 13 65 L 17 65 L 17 72 C 17 79 21 84 28 84 L 72 84 C 79 84 83 79 83 72 L 83 65 L 87 65 C 90 65 91 63 91 60 L 91 49 C 91 46 90 44 87 44 L 83 44 L 83 38 C 83 31 79 27 72 27 L 54 27 L 54 22 C 56 21 57 19 57 17 C 57 13 54 10 50 10 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 55.0,
                spacing: 22.0,
                scale: 1.0,
            },
        },
    }
}

/// Curated extra geometric silhouette presets available in Bot Studio & Inspector.
pub fn gallery_silhouettes() -> Vec<BotSilhouetteSpec> {
    vec![
        BotSilhouetteSpec {
            id: "preset-cloud".to_string(),
            name: "Cloud".to_string(),
            body_path: "M 34 80 L 68 80 C 81 80 90 71 90 59 C 90 48 82 40 72 39 C 69 25 57 17 43 19 C 32 21 24 29 22 40 C 14 42 9 49 9 59 C 9 71 20 80 34 80 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 55.0,
                spacing: 22.0,
                scale: 1.0,
            },
        },
        BotSilhouetteSpec {
            id: "preset-ghost".to_string(),
            name: "Sprite".to_string(),
            body_path: "M 50 13 C 30 13 18 27 18 48 L 18 79 C 18 84 23 87 28 83 L 34 78 C 38 75 42 75 45 79 L 47 82 C 49 85 51 85 53 82 L 55 79 C 58 75 62 75 66 78 L 72 83 C 77 87 82 84 82 79 L 82 48 C 82 27 70 13 50 13 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 46.0,
                spacing: 21.0,
                scale: 1.05,
            },
        },
        BotSilhouetteSpec {
            id: "preset-mug".to_string(),
            name: "Mug".to_string(),
            // Outer mug + handle (CW in screen Y-down), inner handle cutout (CCW) for a true 3D hole
            body_path: "M 22 24 L 64 24 C 69 24 72 27 72 32 L 72 36 L 78 36 C 87 36 92 42 92 52 C 92 62 87 68 78 68 L 72 68 L 72 74 C 72 81 67 86 60 86 L 26 86 C 19 86 14 81 14 74 L 14 32 C 14 27 17 24 22 24 Z M 72 44 L 72 60 L 77 60 C 81 60 84 57 84 52 C 84 47 81 44 77 44 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 43.0,
                y: 54.0,
                spacing: 20.0,
                scale: 1.0,
            },
        },
        BotSilhouetteSpec {
            id: "preset-sprout".to_string(),
            name: "Sprout".to_string(),
            body_path: "M 50 16 C 32 16 18 32 18 52 C 18 72 31 86 50 86 C 69 86 82 72 82 52 C 82 32 68 16 50 16 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 53.0,
                spacing: 22.0,
                scale: 1.05,
            },
        },
        BotSilhouetteSpec {
            id: "preset-star".to_string(),
            name: "Star".to_string(),
            // Plump rounded 5-point star with generous interior face area
            body_path: "M 50 11 C 54 11 58 24 62 30 C 68 33 85 33 88 38 C 90 42 78 52 75 59 C 75 66 80 82 76 86 C 72 89 58 80 50 79 C 42 80 28 89 24 86 C 20 82 25 66 25 59 C 22 52 10 42 12 38 C 15 33 32 33 38 30 C 42 24 46 11 50 11 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 52.0,
                spacing: 20.0,
                scale: 0.95,
            },
        },
        BotSilhouetteSpec {
            id: "preset-gem".to_string(),
            name: "Crystal".to_string(),
            body_path: "M 50 12 C 54 12 65 20 77 32 C 84 39 86 45 84 54 C 81 66 67 84 54 88 C 51 89 49 89 46 88 C 33 84 19 66 16 54 C 14 45 16 39 23 32 C 35 20 46 12 50 12 Z".to_string(),
            eyes: BotSilhouetteEyes {
                x: 50.0,
                y: 51.0,
                spacing: 22.0,
                scale: 1.0,
            },
        },
    ]
}

/// Looks up a built-in gallery preset by `id`.
pub fn gallery_silhouette_by_id(id: &str) -> Option<BotSilhouetteSpec> {
    gallery_silhouettes().into_iter().find(|s| s.id == id)
}
