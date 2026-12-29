//! Figma-style 7-state spatial comment pins, clustering, revision reconciliation,
//! and version delta summaries for Vibex Artifacts (`UiSurface`).
//!
//! Pure, framework-neutral domain logic shared across desktop GPUI, mobile
//! `nsh`, and TUI clients.

use serde::{Deserialize, Serialize};
use vibex_core::UiSurfacePayload;

/// Normalized proximity radius (`0.0..=1.0`) below which adjacent pins collapse
/// into a single cluster badge (`+N`).
pub const DEFAULT_PIN_CLUSTER_RADIUS_PCT: f32 = 0.055;

/// Complete 7-state lifecycle for a spatial artifact comment pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPinState {
    /// Newly dropped by the user; not yet sent to the Agent.
    Draft,
    /// Staged in the composer batch waiting to dispatch.
    Queued,
    /// Actively being addressed by an Agent turn.
    Working,
    /// A newer artifact revision arrived after dispatch, addressing this pin.
    Changed,
    /// The Agent replied or requested clarification before finalizing.
    NeedsReply,
    /// Marked complete by the user.
    Resolved,
    /// Anchored to an older revision without being dispatched.
    Outdated,
}

impl ArtifactPinState {
    pub const fn is_sendable(self) -> bool {
        matches!(self, Self::Draft | Self::Queued | Self::NeedsReply)
    }

    pub const fn is_open(self) -> bool {
        !matches!(self, Self::Resolved)
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            Self::Draft => "Draft",
            Self::Queued => "Queued",
            Self::Working => "Working",
            Self::Changed => "Updated",
            Self::NeedsReply => "Needs reply",
            Self::Resolved => "Resolved",
            Self::Outdated => "Earlier version",
        }
    }

    pub const fn label_zh_cn(self) -> &'static str {
        match self {
            Self::Draft => "草稿",
            Self::Queued => "待发送",
            Self::Working => "AI 修改中",
            Self::Changed => "已改好",
            Self::NeedsReply => "待回复",
            Self::Resolved => "已解决",
            Self::Outdated => "旧版本",
        }
    }

    pub const fn label_zh_tw(self) -> &'static str {
        match self {
            Self::Draft => "草稿",
            Self::Queued => "待傳送",
            Self::Working => "AI 修改中",
            Self::Changed => "已改好",
            Self::NeedsReply => "待回覆",
            Self::Resolved => "已解決",
            Self::Outdated => "舊版本",
        }
    }
}

/// One spatial comment pin anchored to a normalized `(x_pct, y_pct)` point on
/// an Artifact / `UiSurface`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCommentPin {
    pub id: String,
    pub number: u32,
    pub surface_id: String,
    pub anchor_revision: u32,
    /// Normalized horizontal coordinate (`0.0..=1.0`) within the surface frame.
    pub x_pct: f32,
    /// Normalized vertical coordinate (`0.0..=1.0`) within the surface frame.
    pub y_pct: f32,
    /// Optional human-readable target label (e.g. `"Header"` or `"Chart #1"`).
    pub region_label: Option<String>,
    pub comment: String,
    pub state: ArtifactPinState,
    pub agent_label: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ArtifactCommentPin {
    pub fn clamped_coords(x_pct: f32, y_pct: f32) -> (f32, f32) {
        (x_pct.clamp(0.03, 0.97), y_pct.clamp(0.04, 0.96))
    }
}

/// Rendered display marker on the artifact canvas: either a single pin or a
/// spatial cluster when multiple pins sit within `radius_pct`.
#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactPinDisplayItem {
    Single(ArtifactCommentPin),
    Cluster {
        x_pct: f32,
        y_pct: f32,
        pins: Vec<ArtifactCommentPin>,
    },
}

/// Groups spatially overlapping pins into cluster markers while preserving
/// stable pin ordering.
pub fn cluster_artifact_pins(
    pins: &[ArtifactCommentPin],
    radius_pct: f32,
) -> Vec<ArtifactPinDisplayItem> {
    let radius_sq = radius_pct.max(0.0) * radius_pct.max(0.0);
    let mut visited = vec![false; pins.len()];
    let mut out = Vec::new();

    for i in 0..pins.len() {
        if visited[i] {
            continue;
        }
        visited[i] = true;
        let mut group = vec![pins[i].clone()];
        let (ax, ay) = (pins[i].x_pct, pins[i].y_pct);

        for j in (i + 1)..pins.len() {
            if visited[j] {
                continue;
            }
            let dx = pins[j].x_pct - ax;
            let dy = pins[j].y_pct - ay;
            if dx * dx + dy * dy <= radius_sq {
                visited[j] = true;
                group.push(pins[j].clone());
            }
        }

        if group.len() == 1 {
            out.push(ArtifactPinDisplayItem::Single(group.remove(0)));
        } else {
            let count = group.len() as f32;
            let cx = group.iter().map(|p| p.x_pct).sum::<f32>() / count;
            let cy = group.iter().map(|p| p.y_pct).sum::<f32>() / count;
            out.push(ArtifactPinDisplayItem::Cluster {
                x_pct: cx,
                y_pct: cy,
                pins: group,
            });
        }
    }
    out
}

/// Marks all sendable pins with non-empty comments as [`ArtifactPinState::Working`]
/// and returns the exact batch dispatched to the Agent.
pub fn mark_pins_working_for_dispatch(
    pins: &mut [ArtifactCommentPin],
    agent_label: Option<String>,
    now_ms: i64,
) -> Vec<ArtifactCommentPin> {
    let mut dispatched = Vec::new();
    for pin in pins.iter_mut() {
        if pin.state.is_sendable() && !pin.comment.trim().is_empty() {
            pin.state = ArtifactPinState::Working;
            pin.agent_label = agent_label.clone();
            pin.updated_at_ms = now_ms;
            dispatched.push(pin.clone());
        }
    }
    dispatched
}

/// Reconciles pin lifecycle states when a newer artifact revision arrives.
///
/// - [`ArtifactPinState::Working`] pins anchored to an earlier revision promote
///   to [`ArtifactPinState::Changed`] (rendered with a green check corner dot).
/// - Unsent [`ArtifactPinState::Draft`] pins anchored to a strictly older
///   revision transition to [`ArtifactPinState::Outdated`] only when their text
///   is empty; non-empty drafts keep their comment editable.
///
/// Returns how many pins transitioned.
pub fn reconcile_pins_on_new_revision(
    pins: &mut [ArtifactCommentPin],
    latest_revision: u32,
    now_ms: i64,
) -> usize {
    let mut transitions = 0usize;
    for pin in pins.iter_mut() {
        if pin.anchor_revision < latest_revision {
            match pin.state {
                ArtifactPinState::Working => {
                    pin.state = ArtifactPinState::Changed;
                    pin.anchor_revision = latest_revision;
                    pin.updated_at_ms = now_ms;
                    transitions += 1;
                }
                ArtifactPinState::Draft if pin.comment.trim().is_empty() => {
                    pin.state = ArtifactPinState::Outdated;
                    pin.updated_at_ms = now_ms;
                    transitions += 1;
                }
                _ => {}
            }
        }
    }
    transitions
}

/// Formats a clean, unambiguous review batch prompt instructing the Agent to
/// revise the Artifact into the next version (`v{revision + 1}`).
pub fn format_artifact_pin_batch_prompt(
    surface_title: &str,
    surface_id: &str,
    revision: u32,
    pins: &[ArtifactCommentPin],
) -> String {
    let title = if surface_title.trim().is_empty() {
        surface_id
    } else {
        surface_title.trim()
    };
    let mut out = format!(
        "Please update artifact \"{title}\" (`{surface_id}`, currently v{revision}) based on these spatial review annotations:\n"
    );
    for pin in pins {
        let x = (pin.x_pct * 100.0).round() as u32;
        let y = (pin.y_pct * 100.0).round() as u32;
        let location = match pin.region_label.as_deref().map(str::trim) {
            Some(label) if !label.is_empty() => format!("{label} @ ({x}%, {y}%)"),
            _ => format!("position ({x}%, {y}%)"),
        };
        out.push_str(&format!(
            "\n{}. [{}] {}",
            pin.number,
            location,
            pin.comment.trim()
        ));
    }
    out.push_str(&format!(
        "\n\nPublish the updated artifact in place (`vibex_update_ui`) as v{}.",
        revision.saturating_add(1)
    ));
    out
}

/// Structured representation parsed back from a dispatched artifact annotation
/// batch prompt so chat timelines render a crisp human-readable review card
/// instead of raw English agent instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedArtifactPinEntry {
    pub number: u32,
    pub location: String,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedArtifactPinBatch {
    pub title: String,
    pub surface_id: String,
    pub from_revision: u32,
    pub to_revision: Option<u32>,
    pub pins: Vec<ParsedArtifactPinEntry>,
    pub trailing_note: Option<String>,
}

/// Parses a message generated by [`format_artifact_pin_batch_prompt`] back into
/// structured fields for rich timeline rendering.
pub fn parse_artifact_pin_batch_prompt(body: &str) -> Option<ParsedArtifactPinBatch> {
    let trimmed = body.trim();
    let rest = trimmed.strip_prefix("Please update artifact \"")?;
    let (title, after_title) = rest.split_once("\" (`")?;
    let (surface_id, after_id) = after_title.split_once("`, currently v")?;
    let (rev_str, after_rev) =
        after_id.split_once(") based on these spatial review annotations:")?;
    let from_revision: u32 = rev_str.trim().parse().ok()?;

    let mut pins = Vec::new();
    let mut to_revision = None;
    let mut trailing_lines = Vec::new();
    let mut seen_footer = false;

    for raw_line in after_rev.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if !seen_footer
            && let Some(after_footer) =
                line.strip_prefix("Publish the updated artifact in place (`vibex_update_ui`) as v")
        {
            to_revision = after_footer
                .trim_end_matches('.')
                .trim()
                .parse::<u32>()
                .ok();
            seen_footer = true;
            continue;
        }
        if !seen_footer
            && let Some((num_part, rest_pin)) = line.split_once(". [")
            && let Ok(number) = num_part.trim().parse::<u32>()
            && let Some((loc_raw, comment)) = rest_pin.split_once(']')
        {
            let loc_clean = loc_raw
                .trim()
                .strip_prefix("position (")
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(loc_raw.trim())
                .to_string();
            pins.push(ParsedArtifactPinEntry {
                number,
                location: loc_clean,
                comment: comment.trim().to_string(),
            });
            continue;
        }
        if seen_footer {
            trailing_lines.push(line);
        } else if let Some(last) = pins.last_mut() {
            if !last.comment.is_empty() {
                last.comment.push('\n');
            }
            last.comment.push_str(line);
        }
    }

    if pins.is_empty() {
        return None;
    }

    let trailing_note = (!trailing_lines.is_empty()).then(|| trailing_lines.join("\n"));

    Some(ParsedArtifactPinBatch {
        title: title.to_string(),
        surface_id: surface_id.to_string(),
        from_revision,
        to_revision,
        pins,
        trailing_note,
    })
}

/// Concise diff summary between two consecutive revisions of a `UiSurface`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSurfaceRevisionDelta {
    pub from_revision: u32,
    pub to_revision: u32,
    pub bullets: Vec<String>,
}

/// Summarizes visible structural/content changes between `prev` and `next`.
pub fn summarize_ui_surface_revision_delta(
    prev: &UiSurfacePayload,
    next: &UiSurfacePayload,
) -> UiSurfaceRevisionDelta {
    let mut bullets = Vec::new();
    if prev.title != next.title {
        bullets.push(format!("Title: \"{}\" -> \"{}\"", prev.title, next.title));
    }
    if prev.subtitle != next.subtitle {
        bullets.push("Subtitle updated".to_string());
    }
    if prev.status != next.status {
        bullets.push(format!("Status: {:?} -> {:?}", prev.status, next.status));
    }
    if prev.spec != next.spec {
        let prev_nodes = prev
            .spec
            .as_ref()
            .map(|s| count_spec_nodes(&s.root))
            .unwrap_or(0);
        let next_nodes = next
            .spec
            .as_ref()
            .map(|s| count_spec_nodes(&s.root))
            .unwrap_or(0);
        if prev_nodes != next_nodes {
            bullets.push(format!("UI nodes: {prev_nodes} -> {next_nodes}"));
        } else {
            bullets.push("Structured card content revised".to_string());
        }
    }
    if prev.fallback_markdown != next.fallback_markdown {
        let diff = next.fallback_markdown.len() as isize - prev.fallback_markdown.len() as isize;
        let sign = if diff >= 0 { "+" } else { "" };
        bullets.push(format!("Summary markdown ({sign}{diff} bytes)"));
    }
    if prev.html_meta != next.html_meta {
        bullets.push("HTML canvas snapshot refreshed".to_string());
    }
    if bullets.is_empty() {
        bullets.push("Metadata / revision refreshed".to_string());
    }
    UiSurfaceRevisionDelta {
        from_revision: prev.revision,
        to_revision: next.revision,
        bullets,
    }
}

fn count_spec_nodes(node: &vibex_core::UiNode) -> usize {
    use vibex_core::UiNodeKind;
    let children = match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            children.iter().map(count_spec_nodes).sum::<usize>()
        }
        UiNodeKind::Tabs { tabs, .. } => tabs
            .iter()
            .flat_map(|t| t.children.iter())
            .map(count_spec_nodes)
            .sum::<usize>(),
        _ => 0,
    };
    1 + children
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pin(id: &str, number: u32, x: f32, y: f32, comment: &str) -> ArtifactCommentPin {
        ArtifactCommentPin {
            id: id.to_string(),
            number,
            surface_id: "surf_1".to_string(),
            anchor_revision: 1,
            x_pct: x,
            y_pct: y,
            region_label: None,
            comment: comment.to_string(),
            state: ArtifactPinState::Draft,
            agent_label: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        }
    }

    #[test]
    fn clusters_nearby_pins_and_keeps_distant_pins_separate() {
        let pins = vec![
            sample_pin("p1", 1, 0.20, 0.30, "Fix title"),
            sample_pin("p2", 2, 0.22, 0.31, "Adjust padding"),
            sample_pin("p3", 3, 0.80, 0.75, "Switch chart"),
        ];
        let items = cluster_artifact_pins(&pins, DEFAULT_PIN_CLUSTER_RADIUS_PCT);
        assert_eq!(items.len(), 2);
        match &items[0] {
            ArtifactPinDisplayItem::Cluster { pins, .. } => assert_eq!(pins.len(), 2),
            other => panic!("expected cluster, got {other:?}"),
        }
        assert!(matches!(items[1], ArtifactPinDisplayItem::Single(_)));
    }

    #[test]
    fn dispatch_and_new_revision_drive_seven_state_lifecycle() {
        let mut pins = vec![
            sample_pin("p1", 1, 0.42, 0.28, "Make headline shorter"),
            sample_pin("p2", 2, 0.65, 0.60, "Use bar chart here"),
        ];
        let batch = mark_pins_working_for_dispatch(&mut pins, Some("Claude".to_string()), 2_000);
        assert_eq!(batch.len(), 2);
        assert!(pins.iter().all(|p| p.state == ArtifactPinState::Working));

        let prompt = format_artifact_pin_batch_prompt("Q4 Deck", "surf_1", 1, &batch);
        assert!(prompt.contains("Q4 Deck"));
        assert!(prompt.contains("1. [position (42%, 28%)] Make headline shorter"));
        assert!(prompt.contains("v2"));

        let promoted = reconcile_pins_on_new_revision(&mut pins, 2, 3_000);
        assert_eq!(promoted, 2);
        assert!(pins.iter().all(|p| p.state == ArtifactPinState::Changed));
        assert!(pins.iter().all(|p| p.anchor_revision == 2));

        let parsed = parse_artifact_pin_batch_prompt(&prompt).expect("should parse batch prompt");
        assert_eq!(parsed.title, "Q4 Deck");
        assert_eq!(parsed.surface_id, "surf_1");
        assert_eq!(parsed.from_revision, 1);
        assert_eq!(parsed.to_revision, Some(2));
        assert_eq!(parsed.pins.len(), 2);
        assert_eq!(parsed.pins[0].number, 1);
        assert_eq!(parsed.pins[0].location, "42%, 28%");
        assert_eq!(parsed.pins[0].comment, "Make headline shorter");
    }
}
