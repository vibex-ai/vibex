//! Native Mermaid and PlantUML diagram rendering plugin for `gpui-base`'s `TextView`.
//!
//! Intercepts fenced code blocks tagged `mermaid`, `plantuml`, `puml`, or `uml`,
//! parses common diagram families on the Markdown parser thread, builds a
//! theme-aware SVG, and rasterizes it once per `(source, theme_palette)` into a
//! bounded `RenderImage` cache via `resvg` using Vibex's embedded Latin + CJK
//! fonts (`IBM Plex Sans` and `WenQuanYi Micro Hei`).
//!
//! Diagrams whose syntax is unrecognized or empty return `None` from `parse`,
//! falling back cleanly to `TextView`'s standard code block presentation.

use std::{
    collections::{BTreeMap, HashMap, VecDeque, hash_map::DefaultHasher},
    f32::consts::PI,
    fmt::Write as _,
    hash::{Hash, Hasher},
    sync::{Arc, Mutex, OnceLock},
};

use gpui::{
    App, Hsla, IntoElement, ObjectFit, ParentElement as _, RenderImage, SharedString, Styled as _,
    StyledImage as _, Window, div, img, px,
};
use gpui_base::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast};
use gpui_component::{ActiveTheme as _, Sizable as _, clipboard::Clipboard, h_flex, v_flex};
use image::{Frame, RgbaImage};

use crate::locale;

const DIAGRAM_NODE_NAME: &str = "vibex-diagram";
const DIAGRAM_CACHE_CAPACITY: usize = 24;
const DIAGRAM_RASTER_SCALE: f32 = 2.0;
const DIAGRAM_MAX_RASTER_DIM: u32 = 2200;

/// Block-level `MarkdownPlugin` for Mermaid and PlantUML fenced code blocks.
#[derive(Default, Clone, Copy)]
pub struct DiagramMarkdownPlugin;

impl DiagramMarkdownPlugin {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandaloneDiagramEngine {
    Mermaid,
    PlantUml,
}

impl StandaloneDiagramEngine {
    pub(crate) fn for_path(path: &str) -> Option<Self> {
        match std::path::Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("mmd" | "mermaid") => Some(Self::Mermaid),
            Some("puml" | "plantuml") => Some(Self::PlantUml),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Mermaid => "Mermaid",
            Self::PlantUml => "PlantUML",
        }
    }
}

#[derive(Clone)]
pub(crate) struct StandaloneDiagramRender {
    pub(crate) engine: StandaloneDiagramEngine,
    pub(crate) kind_label: &'static str,
    pub(crate) svg: Arc<str>,
    pub(crate) image: Arc<RenderImage>,
    pub(crate) logical_width: f32,
    pub(crate) logical_height: f32,
}

/// Parses and renders a standalone `.mmd`/`.mermaid`/`.puml`/`.plantuml` document
/// using the current Vibex theme palette and the shared bounded `RenderImage` cache.
pub(crate) fn render_standalone_diagram(
    path: &str,
    source: &str,
    theme: &gpui_component::Theme,
) -> Result<StandaloneDiagramRender, String> {
    let engine = StandaloneDiagramEngine::for_path(path)
        .ok_or_else(|| "Unsupported diagram extension".to_string())?;
    let palette = DiagramPalette::from_theme(theme);
    render_standalone_diagram_with_palette(engine, source, &palette)
}

fn render_standalone_diagram_with_palette(
    engine: StandaloneDiagramEngine,
    source: &str,
    palette: &DiagramPalette,
) -> Result<StandaloneDiagramRender, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("Diagram source is empty".to_string());
    }
    let diagram = match engine {
        StandaloneDiagramEngine::Mermaid => parse_mermaid(trimmed).ok_or_else(|| {
            "Unrecognized Mermaid diagram syntax (supported: flowchart, sequence, class, state, er, pie)"
                .to_string()
        })?,
        StandaloneDiagramEngine::PlantUml => parse_plantuml(trimmed).ok_or_else(|| {
            "Unrecognized PlantUML diagram syntax (supported: sequence, class, component, state)"
                .to_string()
        })?,
    };
    let (svg, logical_width, logical_height) = render_diagram_svg(&diagram, palette);
    let rendered = render_diagram_cached(trimmed, &diagram, palette)
        .ok_or_else(|| "Failed to rasterize diagram SVG".to_string())?;
    Ok(StandaloneDiagramRender {
        engine,
        kind_label: diagram.kind_label(),
        svg: Arc::<str>::from(svg),
        image: rendered.image,
        logical_width,
        logical_height,
    })
}

/// Rasterizes a generated diagram SVG into a 2x HiDPI PNG byte buffer for export.
pub(crate) fn rasterize_svg_to_png_bytes(
    svg: &str,
    logical_width: f32,
    logical_height: f32,
) -> Result<Vec<u8>, String> {
    let options = resvg::usvg::Options {
        font_family: "IBM Plex Sans".to_string(),
        fontdb: diagram_font_database(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &options)
        .map_err(|err| format!("Failed to parse diagram SVG: {err}"))?;
    let max_scale_w = DIAGRAM_MAX_RASTER_DIM as f32 / logical_width.max(1.0);
    let max_scale_h = DIAGRAM_MAX_RASTER_DIM as f32 / logical_height.max(1.0);
    let scale = DIAGRAM_RASTER_SCALE
        .min(max_scale_w)
        .min(max_scale_h)
        .max(0.5);
    let pixel_w = (logical_width * scale).ceil().max(1.0) as u32;
    let pixel_h = (logical_height * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_w, pixel_h)
        .ok_or_else(|| "Failed to allocate PNG raster buffer".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|err| format!("Failed to encode diagram PNG: {err}"))
}

#[derive(Debug, Clone, PartialEq)]
struct ParsedDiagramBlock {
    engine: DiagramEngine,
    raw: SharedString,
    diagram: Diagram,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagramEngine {
    Mermaid,
    PlantUml,
}

#[derive(Debug, Clone, PartialEq)]
enum Diagram {
    Flowchart(FlowchartDiagram),
    Sequence(SequenceDiagram),
    Class(ClassDiagram),
    State(FlowchartDiagram),
    Er(ErDiagram),
    Pie(PieDiagram),
}

impl Diagram {
    fn kind_label(&self) -> &'static str {
        match self {
            Self::Flowchart(_) => "Flowchart",
            Self::Sequence(_) => "Sequence",
            Self::Class(_) => "Class",
            Self::State(_) => "State",
            Self::Er(_) => "ER",
            Self::Pie(_) => "Pie",
        }
    }

    fn summary_text(&self) -> String {
        match self {
            Self::Flowchart(f) | Self::State(f) => f
                .nodes
                .iter()
                .map(|n| n.label.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            Self::Sequence(s) => {
                let mut parts: Vec<&str> =
                    s.participants.iter().map(|p| p.label.as_str()).collect();
                parts.extend(s.events.iter().map(|e| match e {
                    SeqEvent::Message { label, .. } | SeqEvent::Note { text: label, .. } => {
                        label.as_str()
                    }
                }));
                parts.join(" ")
            }
            Self::Class(c) => c
                .classes
                .iter()
                .map(|cl| cl.name.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            Self::Er(e) => e
                .entities
                .iter()
                .map(|en| en.name.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            Self::Pie(p) => {
                let mut out = Vec::new();
                if let Some(title) = &p.title {
                    out.push(title.as_str());
                }
                out.extend(p.slices.iter().map(|s| s.label.as_str()));
                out.join(" ")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowDirection {
    TopDown,
    BottomUp,
    LeftRight,
    RightLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowShape {
    Rect,
    Rounded,
    Stadium,
    Diamond,
    Circle,
    Database,
    StateEndpoint,
}

#[derive(Debug, Clone, PartialEq)]
struct FlowNode {
    id: String,
    label: String,
    shape: FlowShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeStyle {
    Solid,
    Dashed,
    Thick,
}

#[derive(Debug, Clone, PartialEq)]
struct FlowEdge {
    from: String,
    to: String,
    label: Option<String>,
    style: EdgeStyle,
    directed: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct FlowchartDiagram {
    direction: FlowDirection,
    nodes: Vec<FlowNode>,
    edges: Vec<FlowEdge>,
}

#[derive(Debug, Clone, PartialEq)]
struct SeqParticipant {
    id: String,
    label: String,
    is_actor: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum SeqEvent {
    Message {
        from: String,
        to: String,
        label: String,
        dashed: bool,
    },
    Note {
        participant: String,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct SequenceDiagram {
    participants: Vec<SeqParticipant>,
    events: Vec<SeqEvent>,
}

#[derive(Debug, Clone, PartialEq)]
struct ClassBox {
    name: String,
    stereotype: Option<String>,
    fields: Vec<String>,
    methods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct ClassRelation {
    from: String,
    to: String,
    label: Option<String>,
    dashed: bool,
    marker: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
struct ClassDiagram {
    classes: Vec<ClassBox>,
    relations: Vec<ClassRelation>,
}

#[derive(Debug, Clone, PartialEq)]
struct ErEntity {
    name: String,
    attributes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct ErRelation {
    from: String,
    to: String,
    label: String,
    cardinality: String,
}

#[derive(Debug, Clone, PartialEq)]
struct ErDiagram {
    entities: Vec<ErEntity>,
    relations: Vec<ErRelation>,
}

#[derive(Debug, Clone, PartialEq)]
struct PieSlice {
    label: String,
    value: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct PieDiagram {
    title: Option<String>,
    slices: Vec<PieSlice>,
}

impl MarkdownPlugin for DiagramMarkdownPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        DIAGRAM_NODE_NAME
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Code(code) = node else {
            return None;
        };
        let lang = code.lang.as_deref()?.trim().to_ascii_lowercase();
        let engine = match lang.as_str() {
            "mermaid" => DiagramEngine::Mermaid,
            "plantuml" | "puml" | "uml" => DiagramEngine::PlantUml,
            _ => return None,
        };
        let raw = code.value.trim();
        if raw.is_empty() {
            return None;
        }
        let diagram = match engine {
            DiagramEngine::Mermaid => parse_mermaid(raw)?,
            DiagramEngine::PlantUml => parse_plantuml(raw)?,
        };
        let summary = diagram.summary_text();
        let kind_label = diagram.kind_label();
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("```{lang}\n{raw}\n```"));
        Some(
            MarkdownNode::new(
                DIAGRAM_NODE_NAME,
                ParsedDiagramBlock {
                    engine,
                    raw: SharedString::from(raw.to_string()),
                    diagram,
                },
            )
            .text(if summary.is_empty() {
                raw.to_string()
            } else {
                summary
            })
            .markdown(markdown)
            .accessibility_label(format!("{kind_label} diagram")),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(block) = node.data::<ParsedDiagramBlock>() else {
            return div().child(node.as_text().to_string()).into_any_element();
        };
        let theme = cx.theme();
        let palette = DiagramPalette::from_theme(theme);
        let engine_label = match block.engine {
            DiagramEngine::Mermaid => "Mermaid",
            DiagramEngine::PlantUml => "PlantUML",
        };
        let badge = format!("{engine_label} · {}", block.diagram.kind_label());
        let copy_id = SharedString::from(format!(
            "copy-diagram-{}",
            node.source_range().map_or(0, |r| r.start)
        ));
        let radius = theme.semantic_tokens().radius.md;

        let cached = render_diagram_cached(&block.raw, &block.diagram, &palette);

        v_flex()
            .w_full()
            .min_w_0()
            .rounded(radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.28))
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.7))
                    .bg(theme.muted.opacity(0.45))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(badge),
                    )
                    .child(
                        Clipboard::new(copy_id)
                            .xsmall()
                            .value(block.raw.clone())
                            .tooltip(locale::text("Copy source", "复制源码", "複製原始碼"))
                            .accessibility_label(locale::text(
                                "Copy diagram source",
                                "复制图表源码",
                                "複製圖表原始碼",
                            )),
                    ),
            )
            .child(match cached {
                Some(rendered) => div()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(
                        img(rendered.image)
                            .w(px(rendered.logical_width))
                            .h(px(rendered.logical_height))
                            .max_w_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element(),
                None => div()
                    .w_full()
                    .p_3()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(block.raw.clone())
                    .into_any_element(),
            })
            .into_any_element()
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct DiagramPalette {
    is_dark: bool,
    bg: [u8; 3],
    node_fill: [u8; 3],
    node_alt_fill: [u8; 3],
    border: [u8; 3],
    accent: [u8; 3],
    fg: [u8; 3],
    muted_fg: [u8; 3],
    series: [[u8; 3]; 6],
}

impl DiagramPalette {
    fn from_theme(theme: &gpui_component::Theme) -> Self {
        let to_rgb = |c: Hsla| -> [u8; 3] {
            let rgba = c.to_rgb();
            [
                (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            ]
        };
        let accent = to_rgb(theme.link);
        let series = [
            to_rgb(theme.chart_1),
            to_rgb(theme.chart_2),
            to_rgb(theme.chart_3),
            to_rgb(theme.chart_4),
            to_rgb(theme.chart_5),
            accent,
        ];
        Self {
            is_dark: theme.is_dark(),
            bg: to_rgb(theme.background),
            node_fill: to_rgb(theme.secondary),
            node_alt_fill: to_rgb(theme.muted),
            border: to_rgb(theme.border),
            accent,
            fg: to_rgb(theme.foreground),
            muted_fg: to_rgb(theme.muted_foreground),
            series,
        }
    }

    fn hex(rgb: [u8; 3]) -> String {
        format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
    }
}

#[derive(Clone)]
struct RenderedDiagram {
    image: Arc<RenderImage>,
    logical_width: f32,
    logical_height: f32,
}

fn diagram_cache() -> &'static Mutex<VecDeque<(u64, RenderedDiagram)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(u64, RenderedDiagram)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(DIAGRAM_CACHE_CAPACITY)))
}

fn diagram_font_database() -> Arc<resvg::usvg::fontdb::Database> {
    static FONT_DATABASE: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONT_DATABASE
        .get_or_init(|| {
            let mut database = resvg::usvg::fontdb::Database::new();
            database.load_font_source(resvg::usvg::fontdb::Source::Binary(Arc::new(
                crate::assets::IBM_PLEX_SANS_REGULAR,
            )));
            database.load_font_source(resvg::usvg::fontdb::Source::Binary(Arc::new(
                crate::assets::WQY_MICROHEI,
            )));
            database.set_sans_serif_family("IBM Plex Sans");
            database.set_serif_family("IBM Plex Sans");
            database.set_monospace_family("IBM Plex Sans");
            Arc::new(database)
        })
        .clone()
}

fn render_diagram_cached(
    raw: &str,
    diagram: &Diagram,
    palette: &DiagramPalette,
) -> Option<RenderedDiagram> {
    let mut hasher = DefaultHasher::new();
    raw.hash(&mut hasher);
    palette.hash(&mut hasher);
    let key = hasher.finish();

    {
        let mut cache = diagram_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
            let entry = cache.remove(pos)?;
            let value = entry.1.clone();
            cache.push_back(entry);
            return Some(value);
        }
    }

    let (svg, logical_w, logical_h) = render_diagram_svg(diagram, palette);
    let rendered = rasterize_svg_to_render_image(&svg, logical_w, logical_h)?;

    let mut cache = diagram_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= DIAGRAM_CACHE_CAPACITY {
        cache.pop_front();
    }
    cache.push_back((key, rendered.clone()));
    Some(rendered)
}

fn rasterize_svg_to_render_image(
    svg: &str,
    logical_width: f32,
    logical_height: f32,
) -> Option<RenderedDiagram> {
    let options = resvg::usvg::Options {
        font_family: "IBM Plex Sans".to_string(),
        fontdb: diagram_font_database(),
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &options).ok()?;
    let max_scale_w = DIAGRAM_MAX_RASTER_DIM as f32 / logical_width.max(1.0);
    let max_scale_h = DIAGRAM_MAX_RASTER_DIM as f32 / logical_height.max(1.0);
    let scale = DIAGRAM_RASTER_SCALE
        .min(max_scale_w)
        .min(max_scale_h)
        .max(0.5);
    let pixel_w = (logical_width * scale).ceil().max(1.0) as u32;
    let pixel_h = (logical_height * scale).ceil().max(1.0) as u32;

    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_w, pixel_h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    // Convert premultiplied RGBA from tiny-skia into straight-alpha BGRA expected by GPUI RenderImage.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        pixel.swap(0, 2);
        if alpha > 0 && alpha < 255 {
            let a = f32::from(alpha) / 255.0;
            pixel[0] = (f32::from(pixel[0]) / a).min(255.0) as u8;
            pixel[1] = (f32::from(pixel[1]) / a).min(255.0) as u8;
            pixel[2] = (f32::from(pixel[2]) / a).min(255.0) as u8;
        }
    }
    let image = RgbaImage::from_raw(pixel_w, pixel_h, pixels)?;
    let render_image = Arc::new(RenderImage::new(vec![Frame::new(image)]));
    Some(RenderedDiagram {
        image: render_image,
        logical_width,
        logical_height,
    })
}

// ---------------------------------------------------------------------------
// Parsers (Mermaid & PlantUML)
// ---------------------------------------------------------------------------

fn parse_mermaid(source: &str) -> Option<Diagram> {
    let lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"))
        .collect();
    let header = *lines.first()?;
    let lower = header.to_ascii_lowercase();

    if lower.starts_with("flowchart") || lower.starts_with("graph") {
        let dir = header
            .split_whitespace()
            .nth(1)
            .map(|d| match d.to_ascii_uppercase().as_str() {
                "LR" => FlowDirection::LeftRight,
                "RL" => FlowDirection::RightLeft,
                "BT" => FlowDirection::BottomUp,
                _ => FlowDirection::TopDown,
            })
            .unwrap_or(FlowDirection::TopDown);
        parse_mermaid_flowchart(&lines[1..], dir).map(Diagram::Flowchart)
    } else if lower.starts_with("sequencediagram") {
        parse_sequence_lines(&lines[1..], false).map(Diagram::Sequence)
    } else if lower.starts_with("classdiagram") {
        parse_class_lines(&lines[1..], false).map(Diagram::Class)
    } else if lower.starts_with("statediagram") {
        parse_state_lines(&lines[1..]).map(Diagram::State)
    } else if lower.starts_with("erdiagram") {
        parse_er_lines(&lines[1..]).map(Diagram::Er)
    } else if lower.starts_with("pie") {
        parse_pie_lines(header, &lines[1..]).map(Diagram::Pie)
    } else {
        None
    }
}

fn parse_plantuml(source: &str) -> Option<Diagram> {
    let lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with('\'')
                && !line.starts_with("@start")
                && !line.starts_with("@end")
                && !line.to_ascii_lowercase().starts_with("skinparam")
                && !line.to_ascii_lowercase().starts_with("autonumber")
                && !line.to_ascii_lowercase().starts_with("hide ")
                && !line.to_ascii_lowercase().starts_with("title ")
        })
        .collect();
    if lines.is_empty() {
        return None;
    }

    let has_class = lines.iter().any(|l| {
        let lower = l.to_ascii_lowercase();
        lower.starts_with("class ")
            || lower.starts_with("interface ")
            || lower.starts_with("abstract ")
            || lower.starts_with("enum ")
            || l.contains("<|--")
            || l.contains("--|>")
            || l.contains("..|>")
            || l.contains("<|..")
            || l.contains("*--")
            || l.contains("o--")
    });
    if has_class && let Some(diagram) = parse_class_lines(&lines, true) {
        return Some(Diagram::Class(diagram));
    }

    let has_state = lines
        .iter()
        .any(|l| l.contains("[*]") || l.to_ascii_lowercase().starts_with("state "));
    if has_state && let Some(diagram) = parse_state_lines(&lines) {
        return Some(Diagram::State(diagram));
    }

    if let Some(diagram) = parse_sequence_lines(&lines, true) {
        return Some(Diagram::Sequence(diagram));
    }

    parse_mermaid_flowchart(&lines, FlowDirection::TopDown).map(Diagram::Flowchart)
}

fn parse_mermaid_flowchart(lines: &[&str], direction: FlowDirection) -> Option<FlowchartDiagram> {
    let mut nodes: Vec<FlowNode> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();

    for raw_line in lines {
        let line = raw_line.trim().trim_end_matches(';');
        let lower = line.to_ascii_lowercase();
        if line.is_empty()
            || lower.starts_with("subgraph ")
            || lower == "end"
            || lower.starts_with("style ")
            || lower.starts_with("classdef ")
            || lower.starts_with("class ")
            || lower.starts_with("linkstyle ")
            || lower.starts_with("direction ")
            || lower.starts_with("click ")
        {
            continue;
        }
        // Parse first edge and any chained edges (`A --> B --> C`).
        if let Some(edge) = split_flow_edge(line) {
            let from_node = parse_flow_node_spec(edge.lhs.trim());
            let (next_target_spec, remainder) = match find_first_flow_edge_start(edge.rhs) {
                Some(idx) => (&edge.rhs[..idx], Some(&edge.rhs[idx..])),
                None => (edge.rhs, None),
            };
            let to_node = parse_flow_node_spec(next_target_spec.trim());
            if !from_node.id.is_empty() && !to_node.id.is_empty() {
                upsert_flow_node(&mut nodes, &mut node_index, from_node.clone());
                upsert_flow_node(&mut nodes, &mut node_index, to_node.clone());
                edges.push(FlowEdge {
                    from: from_node.id.clone(),
                    to: to_node.id.clone(),
                    label: edge.label,
                    style: edge.style,
                    directed: edge.directed,
                });
            }
            if let Some(rest) = remainder {
                let chained = format!("{} {}", to_node.id, rest.trim());
                parse_chained_flow_tail(&chained, &mut nodes, &mut node_index, &mut edges);
            }
        } else {
            let standalone = parse_flow_node_spec(line);
            if !standalone.id.is_empty() && standalone.label != standalone.id {
                upsert_flow_node(&mut nodes, &mut node_index, standalone);
            }
        }
    }

    if nodes.is_empty() {
        return None;
    }
    Some(FlowchartDiagram {
        direction,
        nodes,
        edges,
    })
}

fn parse_chained_flow_tail(
    initial: &str,
    nodes: &mut Vec<FlowNode>,
    node_index: &mut HashMap<String, usize>,
    edges: &mut Vec<FlowEdge>,
) {
    let mut owned = initial.to_string();
    for _ in 0..16 {
        let next = {
            let Some(edge) = split_flow_edge(&owned) else {
                break;
            };
            let from_node = parse_flow_node_spec(edge.lhs.trim());
            let (target_spec, remainder) = match find_first_flow_edge_start(edge.rhs) {
                Some(idx) => (&edge.rhs[..idx], Some(&edge.rhs[idx..])),
                None => (edge.rhs, None),
            };
            let to_node = parse_flow_node_spec(target_spec.trim());
            if !from_node.id.is_empty() && !to_node.id.is_empty() {
                upsert_flow_node(nodes, node_index, from_node.clone());
                upsert_flow_node(nodes, node_index, to_node.clone());
                edges.push(FlowEdge {
                    from: from_node.id.clone(),
                    to: to_node.id.clone(),
                    label: edge.label,
                    style: edge.style,
                    directed: edge.directed,
                });
            }
            remainder.map(|rest| format!("{} {}", to_node.id, rest.trim()))
        };
        match next {
            Some(next_owned) => owned = next_owned,
            None => break,
        }
    }
}

fn upsert_flow_node(
    nodes: &mut Vec<FlowNode>,
    node_index: &mut HashMap<String, usize>,
    candidate: FlowNode,
) {
    if let Some(&idx) = node_index.get(&candidate.id) {
        if nodes[idx].label == nodes[idx].id && candidate.label != candidate.id {
            nodes[idx].label = candidate.label;
            nodes[idx].shape = candidate.shape;
        }
    } else {
        let idx = nodes.len();
        node_index.insert(candidate.id.clone(), idx);
        nodes.push(candidate);
    }
}

fn find_first_flow_edge_start(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth_sq = 0i32;
    let mut depth_pa = 0i32;
    let mut depth_cu = 0i32;
    let mut in_quotes = false;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes {
            continue;
        }
        match b {
            b'[' => depth_sq += 1,
            b']' => depth_sq = (depth_sq - 1).max(0),
            b'(' => depth_pa += 1,
            b')' => depth_pa = (depth_pa - 1).max(0),
            b'{' => depth_cu += 1,
            b'}' => depth_cu = (depth_cu - 1).max(0),
            _ => {}
        }
        if depth_sq == 0 && depth_pa == 0 && depth_cu == 0 {
            let tail = &s[i..];
            if tail.starts_with("-.->")
                || tail.starts_with("-.-")
                || tail.starts_with("==>")
                || tail.starts_with("===")
                || tail.starts_with("-->")
                || tail.starts_with("---")
                || tail.starts_with("->")
                || tail.starts_with("-- ")
                || tail.starts_with("-. ")
                || tail.starts_with("== ")
            {
                return Some(i);
            }
        }
    }
    None
}

struct SplitFlowEdge<'a> {
    lhs: &'a str,
    style: EdgeStyle,
    directed: bool,
    label: Option<String>,
    rhs: &'a str,
}

fn split_flow_edge(line: &str) -> Option<SplitFlowEdge<'_>> {
    let start = find_first_flow_edge_start(line)?;
    let lhs = &line[..start];
    let tail = &line[start..];

    // Check inline-labeled connectors first: `-- text -->`, `-. text .->`, `== text ==>`
    if let Some(rest) = tail.strip_prefix("-- ")
        && let Some(end) = rest.find("-->")
    {
        let label = rest[..end].trim();
        let rhs = &rest[end + 3..];
        return Some(SplitFlowEdge {
            lhs,
            style: EdgeStyle::Solid,
            directed: true,
            label: (!label.is_empty()).then(|| strip_quotes(label).to_string()),
            rhs,
        });
    }
    if let Some(rest) = tail.strip_prefix("-. ")
        && let Some(end) = rest.find(".->")
    {
        let label = rest[..end].trim();
        let rhs = &rest[end + 3..];
        return Some(SplitFlowEdge {
            lhs,
            style: EdgeStyle::Dashed,
            directed: true,
            label: (!label.is_empty()).then(|| strip_quotes(label).to_string()),
            rhs,
        });
    }
    if let Some(rest) = tail.strip_prefix("== ")
        && let Some(end) = rest.find("==>")
    {
        let label = rest[..end].trim();
        let rhs = &rest[end + 3..];
        return Some(SplitFlowEdge {
            lhs,
            style: EdgeStyle::Thick,
            directed: true,
            label: (!label.is_empty()).then(|| strip_quotes(label).to_string()),
            rhs,
        });
    }

    let ((style, directed), mut rhs) = if let Some(r) = tail.strip_prefix("-.->") {
        ((EdgeStyle::Dashed, true), r)
    } else if let Some(r) = tail.strip_prefix("-.-") {
        ((EdgeStyle::Dashed, false), r)
    } else if let Some(r) = tail.strip_prefix("==>") {
        ((EdgeStyle::Thick, true), r)
    } else if let Some(r) = tail.strip_prefix("===") {
        ((EdgeStyle::Thick, false), r)
    } else if let Some(r) = tail.strip_prefix("-->") {
        ((EdgeStyle::Solid, true), r)
    } else if let Some(r) = tail.strip_prefix("---") {
        ((EdgeStyle::Solid, false), r)
    } else {
        let r = tail.strip_prefix("->")?;
        ((EdgeStyle::Solid, true), r)
    };

    rhs = rhs.trim_start();
    let label = if let Some(after_pipe) = rhs.strip_prefix('|')
        && let Some(close) = after_pipe.find('|')
    {
        let lbl = after_pipe[..close].trim();
        rhs = after_pipe[close + 1..].trim_start();
        (!lbl.is_empty()).then(|| strip_quotes(lbl).to_string())
    } else {
        None
    };

    Some(SplitFlowEdge {
        lhs,
        style,
        directed,
        label,
        rhs,
    })
}

fn parse_flow_node_spec(spec: &str) -> FlowNode {
    let spec = spec.trim();
    if spec == "[*]" {
        return FlowNode {
            id: "[*]".to_string(),
            label: String::new(),
            shape: FlowShape::StateEndpoint,
        };
    }

    // Match id followed by shape delimiters.
    let id_end = spec.find(['[', '(', '{']).unwrap_or(spec.len());
    let id = spec[..id_end].trim().trim_matches('"').to_string();
    let rest = spec[id_end..].trim();
    if rest.is_empty() {
        return FlowNode {
            label: id.clone(),
            id,
            shape: FlowShape::Rect,
        };
    }

    let (shape, raw_label) =
        if let Some(inner) = rest.strip_prefix("([").and_then(|s| s.strip_suffix("])")) {
            (FlowShape::Stadium, inner)
        } else if let Some(inner) = rest.strip_prefix("[(").and_then(|s| s.strip_suffix(")]")) {
            (FlowShape::Database, inner)
        } else if let Some(inner) = rest.strip_prefix("((").and_then(|s| s.strip_suffix("))")) {
            (FlowShape::Circle, inner)
        } else if let Some(inner) = rest.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
            (FlowShape::Rect, inner)
        } else if let Some(inner) = rest.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            (FlowShape::Diamond, inner.trim_matches(['{', '}']))
        } else if let Some(inner) = rest.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            (FlowShape::Rounded, inner)
        } else if let Some(inner) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            (FlowShape::Rect, inner)
        } else {
            (FlowShape::Rect, rest)
        };

    let clean_label = strip_quotes(raw_label.trim())
        .replace("<br/>", " / ")
        .replace("<br />", " / ")
        .replace("<br>", " / ");
    let final_id = if id.is_empty() {
        clean_label.clone()
    } else {
        id
    };
    FlowNode {
        id: final_id,
        label: clean_label,
        shape,
    }
}

fn parse_sequence_lines(lines: &[&str], plantuml: bool) -> Option<SequenceDiagram> {
    let mut participants: Vec<SeqParticipant> = Vec::new();
    let mut participant_ix: HashMap<String, usize> = HashMap::new();
    let mut events: Vec<SeqEvent> = Vec::new();

    let ensure_participant =
        |id: &str,
         label: Option<&str>,
         is_actor: bool,
         participants: &mut Vec<SeqParticipant>,
         participant_ix: &mut HashMap<String, usize>| {
            let key = strip_quotes(id.trim()).to_string();
            if key.is_empty() {
                return String::new();
            }
            if let Some(&ix) = participant_ix.get(&key) {
                if let Some(lbl) = label {
                    participants[ix].label = strip_quotes(lbl.trim()).to_string();
                }
                if is_actor {
                    participants[ix].is_actor = true;
                }
            } else {
                let ix = participants.len();
                participant_ix.insert(key.clone(), ix);
                participants.push(SeqParticipant {
                    id: key.clone(),
                    label: label
                        .map(|l| strip_quotes(l.trim()).to_string())
                        .unwrap_or_else(|| key.clone()),
                    is_actor,
                });
            }
            key
        };

    for raw in lines {
        let line = raw.trim();
        let lower = line.to_ascii_lowercase();
        if line.is_empty()
            || lower.starts_with("activate ")
            || lower.starts_with("deactivate ")
            || lower.starts_with("autonumber")
            || lower.starts_with("loop ")
            || lower.starts_with("alt ")
            || lower.starts_with("else")
            || lower.starts_with("opt ")
            || lower == "end"
        {
            continue;
        }
        if lower.starts_with("participant ")
            || lower.starts_with("actor ")
            || (plantuml
                && (lower.starts_with("database ")
                    || lower.starts_with("boundary ")
                    || lower.starts_with("control ")
                    || lower.starts_with("entity ")))
        {
            let is_actor = lower.starts_with("actor ");
            let rest = line.split_once(char::is_whitespace)?.1.trim();
            if let Some((left, right)) = split_ascii_case_insensitive(rest, " as ") {
                if plantuml && left.starts_with('"') {
                    ensure_participant(
                        right,
                        Some(left),
                        is_actor,
                        &mut participants,
                        &mut participant_ix,
                    );
                } else {
                    ensure_participant(
                        left,
                        Some(right),
                        is_actor,
                        &mut participants,
                        &mut participant_ix,
                    );
                }
            } else {
                ensure_participant(rest, None, is_actor, &mut participants, &mut participant_ix);
            }
            continue;
        }
        if lower.starts_with("note ")
            && let Some((head, text)) = line.split_once(':')
        {
            let target = head
                .split_whitespace()
                .last()
                .unwrap_or("")
                .split(',')
                .next()
                .unwrap_or("")
                .trim();
            if !target.is_empty() {
                let id =
                    ensure_participant(target, None, false, &mut participants, &mut participant_ix);
                events.push(SeqEvent::Note {
                    participant: id,
                    text: text.trim().to_string(),
                });
            }
            continue;
        }
        if let Some((from_raw, to_raw, label, dashed)) = parse_sequence_message(line) {
            let from = ensure_participant(
                from_raw,
                None,
                false,
                &mut participants,
                &mut participant_ix,
            );
            let to =
                ensure_participant(to_raw, None, false, &mut participants, &mut participant_ix);
            if !from.is_empty() && !to.is_empty() {
                events.push(SeqEvent::Message {
                    from,
                    to,
                    label,
                    dashed,
                });
            }
        }
    }

    if participants.is_empty() || events.is_empty() {
        return None;
    }
    Some(SequenceDiagram {
        participants,
        events,
    })
}

fn parse_sequence_message(line: &str) -> Option<(&str, &str, String, bool)> {
    const ARROWS: &[(&str, bool, bool)] = &[
        ("-->>", true, false),
        ("->>", false, false),
        ("<<--", true, true),
        ("<<-", false, true),
        ("--x", true, false),
        ("-x", false, false),
        ("--)", true, false),
        ("-)", false, false),
        ("-->", true, false),
        ("->", false, false),
        ("<--", true, true),
        ("<-", false, true),
    ];
    for &(arrow, dashed, reversed) in ARROWS {
        if let Some(pos) = line.find(arrow) {
            let lhs = line[..pos].trim();
            let rhs_all = line[pos + arrow.len()..].trim();
            let (rhs, label) = match rhs_all.split_once(':') {
                Some((target, text)) => (target.trim(), text.trim().to_string()),
                None => (rhs_all, String::new()),
            };
            let rhs = rhs.trim_start_matches(['+', '-']).trim();
            if lhs.is_empty() || rhs.is_empty() {
                return None;
            }
            return if reversed {
                Some((rhs, lhs, label, dashed))
            } else {
                Some((lhs, rhs, label, dashed))
            };
        }
    }
    None
}

fn parse_class_lines(lines: &[&str], plantuml: bool) -> Option<ClassDiagram> {
    let mut classes: Vec<ClassBox> = Vec::new();
    let mut class_ix: HashMap<String, usize> = HashMap::new();
    let mut relations: Vec<ClassRelation> = Vec::new();
    let mut active_class: Option<usize> = None;

    let ensure_class = |name: &str,
                        stereotype: Option<String>,
                        classes: &mut Vec<ClassBox>,
                        class_ix: &mut HashMap<String, usize>|
     -> usize {
        let key = strip_quotes(name.trim()).to_string();
        if let Some(&ix) = class_ix.get(&key) {
            if classes[ix].stereotype.is_none() && stereotype.is_some() {
                classes[ix].stereotype = stereotype;
            }
            ix
        } else {
            let ix = classes.len();
            class_ix.insert(key.clone(), ix);
            classes.push(ClassBox {
                name: key,
                stereotype,
                fields: Vec::new(),
                methods: Vec::new(),
            });
            ix
        }
    };

    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(ix) = active_class {
            if line == "}" {
                active_class = None;
                continue;
            }
            if line.starts_with("<<") && line.ends_with(">>") {
                classes[ix].stereotype = Some(line.to_string());
            } else if line.contains('(') && line.contains(')') {
                classes[ix].methods.push(line.to_string());
            } else {
                classes[ix].fields.push(line.to_string());
            }
            continue;
        }

        let lower = line.to_ascii_lowercase();
        let class_prefix = if lower.starts_with("class ") {
            Some((None, &line[6..]))
        } else if plantuml && lower.starts_with("interface ") {
            Some((Some("«interface»".to_string()), &line[10..]))
        } else if plantuml && lower.starts_with("abstract class ") {
            Some((Some("«abstract»".to_string()), &line[15..]))
        } else if plantuml && lower.starts_with("abstract ") {
            Some((Some("«abstract»".to_string()), &line[9..]))
        } else if plantuml && lower.starts_with("enum ") {
            Some((Some("«enum»".to_string()), &line[5..]))
        } else {
            None
        };
        if let Some((stereotype, rest)) = class_prefix {
            let opens_block = rest.ends_with('{');
            let header = rest.trim_end_matches('{').trim();
            let name = header.split_whitespace().next().unwrap_or(header);
            if !name.is_empty() {
                let ix = ensure_class(name, stereotype, &mut classes, &mut class_ix);
                if opens_block {
                    active_class = Some(ix);
                }
            }
            continue;
        }

        if let Some((from, to, label, dashed, marker)) = parse_class_relation(line) {
            ensure_class(from, None, &mut classes, &mut class_ix);
            ensure_class(to, None, &mut classes, &mut class_ix);
            relations.push(ClassRelation {
                from: strip_quotes(from).to_string(),
                to: strip_quotes(to).to_string(),
                label,
                dashed,
                marker,
            });
            continue;
        }

        // Mermaid member line: `ClassName : +method()`
        if let Some((cls, member)) = line.split_once(':') {
            let cls = cls.trim();
            let member = member.trim();
            if !cls.is_empty() && !cls.contains(' ') && !member.is_empty() {
                let ix = ensure_class(cls, None, &mut classes, &mut class_ix);
                if member.contains('(') && member.contains(')') {
                    classes[ix].methods.push(member.to_string());
                } else {
                    classes[ix].fields.push(member.to_string());
                }
            }
        }
    }

    if classes.is_empty() {
        return None;
    }
    Some(ClassDiagram { classes, relations })
}

fn parse_class_relation(line: &str) -> Option<(&str, &str, Option<String>, bool, &'static str)> {
    const RELATORS: &[(&str, bool, &str)] = &[
        ("<|--", false, "◁"),
        ("--|>", false, "▷"),
        ("<|..", true, "◁"),
        ("..|>", true, "▷"),
        ("*--", false, "◆"),
        ("--*", false, "◆"),
        ("o--", false, "◇"),
        ("--o", false, "◇"),
        ("..>", true, "→"),
        ("<..", true, "←"),
        ("-->", false, "→"),
        ("<--", false, "←"),
        ("..", true, ""),
        ("--", false, ""),
    ];
    for &(tok, dashed, marker) in RELATORS {
        if let Some(pos) = line.find(tok) {
            let lhs = line[..pos].trim();
            let rhs_all = line[pos + tok.len()..].trim();
            let (rhs, label) = match rhs_all.split_once(':') {
                Some((t, l)) => (
                    t.trim(),
                    (!l.trim().is_empty()).then(|| l.trim().to_string()),
                ),
                None => (rhs_all, None),
            };
            let lhs = lhs.split_whitespace().next().unwrap_or("");
            let rhs = rhs.split_whitespace().last().unwrap_or("");
            if !lhs.is_empty() && !rhs.is_empty() {
                return Some((lhs, rhs, label, dashed, marker));
            }
        }
    }
    None
}

fn parse_state_lines(lines: &[&str]) -> Option<FlowchartDiagram> {
    let mut nodes: Vec<FlowNode> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();
    let mut endpoint_counter = 0usize;

    let mut ensure_state = |raw_id: &str, label: Option<String>| -> String {
        let trimmed = raw_id.trim();
        if trimmed == "[*]" {
            endpoint_counter += 1;
            let id = format!("__endpoint_{endpoint_counter}");
            upsert_flow_node(
                &mut nodes,
                &mut node_index,
                FlowNode {
                    id: id.clone(),
                    label: String::new(),
                    shape: FlowShape::StateEndpoint,
                },
            );
            return id;
        }
        let id = strip_quotes(trimmed).to_string();
        upsert_flow_node(
            &mut nodes,
            &mut node_index,
            FlowNode {
                id: id.clone(),
                label: label.unwrap_or_else(|| id.clone()),
                shape: FlowShape::Rounded,
            },
        );
        id
    };

    for raw in lines {
        let line = raw.trim();
        if line.is_empty() || line == "}" || line.ends_with('{') {
            continue;
        }
        if line.to_ascii_lowercase().starts_with("state ")
            && let Some((left, right)) = split_ascii_case_insensitive(&line[6..], " as ")
        {
            let _ = ensure_state(right.trim(), Some(strip_quotes(left.trim()).to_string()));
            continue;
        }
        if let Some(pos) = line.find("-->").or_else(|| line.find("->")) {
            let arrow_len = if line[pos..].starts_with("-->") { 3 } else { 2 };
            let lhs = line[..pos].trim();
            let rhs_all = line[pos + arrow_len..].trim();
            let (rhs, label) = match rhs_all.split_once(':') {
                Some((t, l)) => (
                    t.trim(),
                    (!l.trim().is_empty()).then(|| l.trim().to_string()),
                ),
                None => (rhs_all, None),
            };
            if !lhs.is_empty() && !rhs.is_empty() {
                let from = ensure_state(lhs, None);
                let to = ensure_state(rhs, None);
                edges.push(FlowEdge {
                    from,
                    to,
                    label,
                    style: EdgeStyle::Solid,
                    directed: true,
                });
            }
        }
    }

    if nodes.is_empty() {
        return None;
    }
    Some(FlowchartDiagram {
        direction: FlowDirection::TopDown,
        nodes,
        edges,
    })
}

fn parse_er_lines(lines: &[&str]) -> Option<ErDiagram> {
    let mut entities: Vec<ErEntity> = Vec::new();
    let mut entity_ix: HashMap<String, usize> = HashMap::new();
    let mut relations: Vec<ErRelation> = Vec::new();
    let mut active_entity: Option<usize> = None;

    let ensure_entity = |name: &str,
                         entities: &mut Vec<ErEntity>,
                         entity_ix: &mut HashMap<String, usize>|
     -> usize {
        let key = strip_quotes(name.trim()).to_string();
        if let Some(&ix) = entity_ix.get(&key) {
            ix
        } else {
            let ix = entities.len();
            entity_ix.insert(key.clone(), ix);
            entities.push(ErEntity {
                name: key,
                attributes: Vec::new(),
            });
            ix
        }
    };

    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(ix) = active_entity {
            if line == "}" {
                active_entity = None;
                continue;
            }
            entities[ix].attributes.push(line.to_string());
            continue;
        }
        if let Some(name) = line.strip_suffix('{') {
            let name = name.trim();
            if !name.is_empty() {
                let ix = ensure_entity(name, &mut entities, &mut entity_ix);
                active_entity = Some(ix);
            }
            continue;
        }
        // Pattern: `CUSTOMER ||--o{ ORDER : places`
        if let Some((rel_part, label)) = line.split_once(':') {
            let parts: Vec<&str> = rel_part.split_whitespace().collect();
            if parts.len() >= 3 {
                let from = parts[0];
                let card = parts[1];
                let to = parts[2];
                ensure_entity(from, &mut entities, &mut entity_ix);
                ensure_entity(to, &mut entities, &mut entity_ix);
                relations.push(ErRelation {
                    from: strip_quotes(from).to_string(),
                    to: strip_quotes(to).to_string(),
                    label: strip_quotes(label.trim()).to_string(),
                    cardinality: card.to_string(),
                });
            }
        }
    }

    if entities.is_empty() {
        return None;
    }
    Some(ErDiagram {
        entities,
        relations,
    })
}

fn parse_pie_lines(header: &str, lines: &[&str]) -> Option<PieDiagram> {
    let mut title = split_ascii_case_insensitive(header, "title ")
        .map(|(_, t)| strip_quotes(t.trim()).to_string())
        .filter(|t| !t.is_empty());
    let mut slices = Vec::new();

    for raw in lines {
        let line = raw.trim();
        if line.to_ascii_lowercase().starts_with("title ") {
            title = Some(strip_quotes(line[6..].trim()).to_string());
            continue;
        }
        if let Some((label, value_str)) = line.split_once(':')
            && let Ok(value) = value_str.trim().parse::<f64>()
            && value > 0.0
        {
            slices.push(PieSlice {
                label: strip_quotes(label.trim()).to_string(),
                value,
            });
        }
    }

    if slices.is_empty() {
        return None;
    }
    Some(PieDiagram { title, slices })
}

// ---------------------------------------------------------------------------
// SVG Layout & Rendering
// ---------------------------------------------------------------------------

fn render_diagram_svg(diagram: &Diagram, palette: &DiagramPalette) -> (String, f32, f32) {
    match diagram {
        Diagram::Flowchart(flow) | Diagram::State(flow) => render_flowchart_svg(flow, palette),
        Diagram::Sequence(seq) => render_sequence_svg(seq, palette),
        Diagram::Class(cls) => render_class_svg(cls, palette),
        Diagram::Er(er) => render_er_svg(er, palette),
        Diagram::Pie(pie) => render_pie_svg(pie, palette),
    }
}

fn render_flowchart_svg(flow: &FlowchartDiagram, palette: &DiagramPalette) -> (String, f32, f32) {
    let n = flow.nodes.len();
    let id_to_ix: HashMap<&str, usize> = flow
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();

    // Assign layers via bounded relaxation (handles DAGs and gracefully breaks cycles).
    let mut layer = vec![0usize; n];
    for _ in 0..n.min(24) {
        let mut changed = false;
        for edge in &flow.edges {
            if let (Some(&u), Some(&v)) = (
                id_to_ix.get(edge.from.as_str()),
                id_to_ix.get(edge.to.as_str()),
            ) && u != v
                && layer[v] <= layer[u]
                && layer[u] + 1 < n
            {
                layer[v] = layer[u] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let max_layer = layer.iter().copied().max().unwrap_or(0);
    if matches!(
        flow.direction,
        FlowDirection::BottomUp | FlowDirection::RightLeft
    ) {
        for l in &mut layer {
            *l = max_layer - *l;
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, &l) in layer.iter().enumerate() {
        groups.entry(l).or_default().push(idx);
    }

    let sizes: Vec<(f32, f32)> = flow
        .nodes
        .iter()
        .map(|node| match node.shape {
            FlowShape::StateEndpoint => (22.0, 22.0),
            FlowShape::Diamond => {
                let w = (estimate_text_width(&node.label, 12.5) + 46.0).clamp(96.0, 220.0);
                (w, 56.0)
            }
            FlowShape::Circle => {
                let d = (estimate_text_width(&node.label, 12.5) + 28.0).clamp(48.0, 120.0);
                (d, d)
            }
            _ => {
                let w = (estimate_text_width(&node.label, 12.5) + 32.0).clamp(92.0, 240.0);
                (w, 40.0)
            }
        })
        .collect();

    let horizontal = matches!(
        flow.direction,
        FlowDirection::LeftRight | FlowDirection::RightLeft
    );
    let pad = 28.0_f32;
    let gap_major = 54.0_f32;
    let gap_minor = 28.0_f32;

    let mut positions = vec![(0.0_f32, 0.0_f32); n];
    let (total_w, total_h) = if horizontal {
        let mut col_widths = Vec::new();
        let mut col_heights = Vec::new();
        for ids in groups.values() {
            let cw = ids.iter().map(|&i| sizes[i].0).fold(0.0_f32, f32::max);
            let ch = ids.iter().map(|&i| sizes[i].1).sum::<f32>()
                + gap_minor * ids.len().saturating_sub(1) as f32;
            col_widths.push(cw);
            col_heights.push(ch);
        }
        let max_h = col_heights.iter().copied().fold(0.0_f32, f32::max);
        let mut x = pad;
        for ((_, ids), (&cw, &ch)) in groups.iter().zip(col_widths.iter().zip(col_heights.iter())) {
            let mut y = pad + (max_h - ch) * 0.5;
            for &i in ids {
                positions[i] = (x + (cw - sizes[i].0) * 0.5, y);
                y += sizes[i].1 + gap_minor;
            }
            x += cw + gap_major;
        }
        (
            (x - gap_major + pad).max(240.0),
            (max_h + pad * 2.0).max(120.0),
        )
    } else {
        let mut row_heights = Vec::new();
        let mut row_widths = Vec::new();
        for ids in groups.values() {
            let rh = ids.iter().map(|&i| sizes[i].1).fold(0.0_f32, f32::max);
            let rw = ids.iter().map(|&i| sizes[i].0).sum::<f32>()
                + gap_minor * ids.len().saturating_sub(1) as f32;
            row_heights.push(rh);
            row_widths.push(rw);
        }
        let max_w = row_widths.iter().copied().fold(0.0_f32, f32::max);
        let mut y = pad;
        for ((_, ids), (&rh, &rw)) in groups.iter().zip(row_heights.iter().zip(row_widths.iter())) {
            let mut x = pad + (max_w - rw) * 0.5;
            for &i in ids {
                positions[i] = (x, y + (rh - sizes[i].1) * 0.5);
                x += sizes[i].0 + gap_minor;
            }
            y += rh + gap_major;
        }
        (
            (max_w + pad * 2.0).max(240.0),
            (y - gap_major + pad).max(120.0),
        )
    };

    let bg_hex = DiagramPalette::hex(palette.bg);
    let fill_hex = DiagramPalette::hex(palette.node_fill);
    let alt_hex = DiagramPalette::hex(palette.node_alt_fill);
    let border_hex = DiagramPalette::hex(palette.border);
    let accent_hex = DiagramPalette::hex(palette.accent);
    let fg_hex = DiagramPalette::hex(palette.fg);
    let muted_hex = DiagramPalette::hex(palette.muted_fg);

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"##
    );
    let _ = write!(
        svg,
        r##"<rect x="0" y="0" width="{total_w:.0}" height="{total_h:.0}" fill="{bg_hex}" fill-opacity="0"/>"##
    );

    // Draw edges first so nodes sit cleanly on top.
    for edge in &flow.edges {
        let (Some(&u), Some(&v)) = (
            id_to_ix.get(edge.from.as_str()),
            id_to_ix.get(edge.to.as_str()),
        ) else {
            continue;
        };
        let (ux, uy) = positions[u];
        let (uw, uh) = sizes[u];
        let (vx, vy) = positions[v];
        let (vw, vh) = sizes[v];
        let (ucx, ucy) = (ux + uw * 0.5, uy + uh * 0.5);
        let (vcx, vcy) = (vx + vw * 0.5, vy + vh * 0.5);

        let (sx, sy, ex, ey) = if horizontal {
            if ucx <= vcx {
                (ux + uw, ucy, vx, vcy)
            } else {
                (ux, ucy, vx + vw, vcy)
            }
        } else if ucy <= vcy {
            (ucx, uy + uh, vcx, vy)
        } else {
            (ucx, uy, vcx, vy + vh)
        };

        let stroke_w = match edge.style {
            EdgeStyle::Thick => "2.4",
            _ => "1.5",
        };
        let dash = if edge.style == EdgeStyle::Dashed {
            r##" stroke-dasharray="5,4""##
        } else {
            ""
        };
        let (c1x, c1y, c2x, c2y) = if horizontal {
            let mid = (sx + ex) * 0.5;
            (mid, sy, mid, ey)
        } else {
            let mid = (sy + ey) * 0.5;
            (sx, mid, ex, mid)
        };
        let _ = write!(
            svg,
            r##"<path d="M {sx:.1} {sy:.1} C {c1x:.1} {c1y:.1}, {c2x:.1} {c2y:.1}, {ex:.1} {ey:.1}" fill="none" stroke="{muted_hex}" stroke-width="{stroke_w}"{dash}/>"##
        );
        if edge.directed {
            draw_arrowhead(&mut svg, c2x, c2y, ex, ey, &muted_hex);
        }
        if let Some(label) = &edge.label {
            let mx = (sx + ex) * 0.5;
            let my = (sy + ey) * 0.5;
            let lw = estimate_text_width(label, 11.0) + 12.0;
            let _ = write!(
                svg,
                r##"<rect x="{:.1}" y="{:.1}" width="{lw:.1}" height="18" rx="4" fill="{alt_hex}" stroke="{border_hex}" stroke-width="1"/>"##,
                mx - lw * 0.5,
                my - 9.0
            );
            let _ = write!(
                svg,
                r##"<text x="{mx:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="11" fill="{fg_hex}">{}</text>"##,
                my + 4.0,
                escape_xml(label)
            );
        }
    }

    // Draw nodes.
    for (idx, node) in flow.nodes.iter().enumerate() {
        let (x, y) = positions[idx];
        let (w, h) = sizes[idx];
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        match node.shape {
            FlowShape::StateEndpoint => {
                let _ = write!(
                    svg,
                    r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="9" fill="none" stroke="{accent_hex}" stroke-width="1.8"/><circle cx="{cx:.1}" cy="{cy:.1}" r="5.5" fill="{accent_hex}"/>"##
                );
            }
            FlowShape::Diamond => {
                let _ = write!(
                    svg,
                    r##"<polygon points="{cx:.1},{y:.1} {:.1},{cy:.1} {cx:.1},{:.1} {x:.1},{cy:.1}" fill="{fill_hex}" stroke="{accent_hex}" stroke-width="1.5"/>"##,
                    x + w,
                    y + h
                );
            }
            FlowShape::Circle => {
                let r = w.min(h) * 0.5;
                let _ = write!(
                    svg,
                    r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{fill_hex}" stroke="{accent_hex}" stroke-width="1.5"/>"##
                );
            }
            FlowShape::Stadium => {
                let rx = h * 0.5;
                let _ = write!(
                    svg,
                    r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{rx:.1}" fill="{fill_hex}" stroke="{accent_hex}" stroke-width="1.5"/>"##
                );
            }
            FlowShape::Database => {
                let _ = write!(
                    svg,
                    r##"<rect x="{x:.1}" y="{:.1}" width="{w:.1}" height="{:.1}" rx="6" fill="{fill_hex}" stroke="{accent_hex}" stroke-width="1.5"/><ellipse cx="{cx:.1}" cy="{:.1}" rx="{:.1}" ry="6" fill="{alt_hex}" stroke="{accent_hex}" stroke-width="1.4"/>"##,
                    y + 4.0,
                    h - 4.0,
                    y + 6.0,
                    w * 0.5
                );
            }
            FlowShape::Rounded => {
                let _ = write!(
                    svg,
                    r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="10" fill="{fill_hex}" stroke="{accent_hex}" stroke-width="1.5"/>"##
                );
            }
            FlowShape::Rect => {
                let _ = write!(
                    svg,
                    r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6" fill="{fill_hex}" stroke="{border_hex}" stroke-width="1.5"/>"##
                );
            }
        }
        if !node.label.is_empty() {
            let _ = write!(
                svg,
                r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="12.5" fill="{fg_hex}">{}</text>"##,
                cy + 4.5,
                escape_xml(&node.label)
            );
        }
    }

    svg.push_str("</svg>");
    (svg, total_w, total_h)
}

fn render_sequence_svg(seq: &SequenceDiagram, palette: &DiagramPalette) -> (String, f32, f32) {
    let pad_x = 28.0_f32;
    let pad_y = 22.0_f32;
    let box_h = 34.0_f32;
    let col_gap = 34.0_f32;
    let row_step = 42.0_f32;

    let widths: Vec<f32> = seq
        .participants
        .iter()
        .map(|p| (estimate_text_width(&p.label, 12.5) + 28.0).clamp(92.0, 190.0))
        .collect();
    let mut centers = Vec::with_capacity(widths.len());
    let mut x = pad_x;
    for &w in &widths {
        centers.push(x + w * 0.5);
        x += w + col_gap;
    }
    let total_w = (x - col_gap + pad_x).max(280.0);
    let body_top = pad_y + box_h + 18.0;
    let body_h = (seq.events.len() as f32) * row_step + 16.0;
    let bottom_box_y = body_top + body_h;
    let total_h = bottom_box_y + box_h + pad_y;

    let id_to_ix: HashMap<&str, usize> = seq
        .participants
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.as_str(), i))
        .collect();

    let fill_hex = DiagramPalette::hex(palette.node_fill);
    let alt_hex = DiagramPalette::hex(palette.node_alt_fill);
    let border_hex = DiagramPalette::hex(palette.border);
    let accent_hex = DiagramPalette::hex(palette.accent);
    let fg_hex = DiagramPalette::hex(palette.fg);
    let muted_hex = DiagramPalette::hex(palette.muted_fg);

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"##
    );

    // Lifelines and top/bottom participant boxes.
    for (ix, participant) in seq.participants.iter().enumerate() {
        let cx = centers[ix];
        let w = widths[ix];
        let bx = cx - w * 0.5;
        let _ = write!(
            svg,
            r##"<line x1="{cx:.1}" y1="{:.1}" x2="{cx:.1}" y2="{bottom_box_y:.1}" stroke="{border_hex}" stroke-width="1.2" stroke-dasharray="4,4"/>"##,
            pad_y + box_h
        );
        let stroke = if participant.is_actor {
            &accent_hex
        } else {
            &border_hex
        };
        for by in [pad_y, bottom_box_y] {
            let _ = write!(
                svg,
                r##"<rect x="{bx:.1}" y="{by:.1}" width="{w:.1}" height="{box_h:.1}" rx="6" fill="{fill_hex}" stroke="{stroke}" stroke-width="1.5"/>"##
            );
            let _ = write!(
                svg,
                r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="12.5" font-weight="600" fill="{fg_hex}">{}</text>"##,
                by + box_h * 0.5 + 4.5,
                escape_xml(&participant.label)
            );
        }
    }

    // Events.
    for (row_ix, event) in seq.events.iter().enumerate() {
        let y = body_top + (row_ix as f32) * row_step + 16.0;
        match event {
            SeqEvent::Message {
                from,
                to,
                label,
                dashed,
            } => {
                let (Some(&u), Some(&v)) = (id_to_ix.get(from.as_str()), id_to_ix.get(to.as_str()))
                else {
                    continue;
                };
                let sx = centers[u];
                let ex = centers[v];
                let dash = if *dashed {
                    r##" stroke-dasharray="5,4""##
                } else {
                    ""
                };
                if u == v {
                    let loop_x = sx + 34.0;
                    let loop_y = y + 16.0;
                    let _ = write!(
                        svg,
                        r##"<path d="M {sx:.1} {y:.1} L {loop_x:.1} {y:.1} L {loop_x:.1} {loop_y:.1} L {sx:.1} {loop_y:.1}" fill="none" stroke="{accent_hex}" stroke-width="1.5"{dash}/>"##
                    );
                    draw_arrowhead(&mut svg, loop_x, loop_y, sx, loop_y, &accent_hex);
                    if !label.is_empty() {
                        let _ = write!(
                            svg,
                            r##"<text x="{:.1}" y="{:.1}" font-family="IBM Plex Sans, sans-serif" font-size="11.5" fill="{fg_hex}">{}</text>"##,
                            sx + 8.0,
                            y - 5.0,
                            escape_xml(label)
                        );
                    }
                } else {
                    let _ = write!(
                        svg,
                        r##"<line x1="{sx:.1}" y1="{y:.1}" x2="{ex:.1}" y2="{y:.1}" stroke="{accent_hex}" stroke-width="1.5"{dash}/>"##
                    );
                    draw_arrowhead(&mut svg, sx, y, ex, y, &accent_hex);
                    if !label.is_empty() {
                        let mx = (sx + ex) * 0.5;
                        let _ = write!(
                            svg,
                            r##"<text x="{mx:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="11.5" fill="{fg_hex}">{}</text>"##,
                            y - 6.0,
                            escape_xml(label)
                        );
                    }
                }
            }
            SeqEvent::Note { participant, text } => {
                if let Some(&ix) = id_to_ix.get(participant.as_str()) {
                    let cx = centers[ix];
                    let nw = (estimate_text_width(text, 11.5) + 20.0).clamp(90.0, 220.0);
                    let _ = write!(
                        svg,
                        r##"<rect x="{:.1}" y="{:.1}" width="{nw:.1}" height="24" rx="4" fill="{alt_hex}" stroke="{muted_hex}" stroke-width="1"/>"##,
                        cx - nw * 0.5,
                        y - 12.0
                    );
                    let _ = write!(
                        svg,
                        r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="11" fill="{fg_hex}">{}</text>"##,
                        y + 4.0,
                        escape_xml(text)
                    );
                }
            }
        }
    }

    svg.push_str("</svg>");
    (svg, total_w, total_h)
}

fn render_class_svg(diagram: &ClassDiagram, palette: &DiagramPalette) -> (String, f32, f32) {
    let pad = 26.0_f32;
    let col_gap = 36.0_f32;
    let row_gap = 42.0_f32;
    let line_h = 18.0_f32;
    let cols = diagram.classes.len().clamp(1, 3);

    let box_sizes: Vec<(f32, f32)> = diagram
        .classes
        .iter()
        .map(|cls| {
            let max_text = std::iter::once(cls.name.as_str())
                .chain(cls.stereotype.iter().map(String::as_str))
                .chain(cls.fields.iter().map(String::as_str))
                .chain(cls.methods.iter().map(String::as_str))
                .map(|s| estimate_text_width(s, 11.5))
                .fold(0.0_f32, f32::max);
            let w = (max_text + 28.0).clamp(130.0, 270.0);
            let header_h = if cls.stereotype.is_some() { 44.0 } else { 30.0 };
            let fields_h = if cls.fields.is_empty() {
                0.0
            } else {
                cls.fields.len() as f32 * line_h + 12.0
            };
            let methods_h = if cls.methods.is_empty() {
                0.0
            } else {
                cls.methods.len() as f32 * line_h + 12.0
            };
            (w, header_h + fields_h + methods_h)
        })
        .collect();

    let rows = diagram.classes.len().div_ceil(cols);
    let mut col_w = vec![0.0_f32; cols];
    let mut row_h = vec![0.0_f32; rows];
    for (ix, &(w, h)) in box_sizes.iter().enumerate() {
        col_w[ix % cols] = col_w[ix % cols].max(w);
        row_h[ix / cols] = row_h[ix / cols].max(h);
    }

    let mut positions = vec![(0.0_f32, 0.0_f32); diagram.classes.len()];
    let mut y = pad;
    for (r, &rh) in row_h.iter().enumerate() {
        let mut x = pad;
        for (c, &cw) in col_w.iter().enumerate() {
            let ix = r * cols + c;
            if ix < diagram.classes.len() {
                positions[ix] = (x + (cw - box_sizes[ix].0) * 0.5, y);
            }
            x += cw + col_gap;
        }
        y += rh + row_gap;
    }

    let total_w = (col_w.iter().sum::<f32>() + col_gap * cols.saturating_sub(1) as f32 + pad * 2.0)
        .max(260.0);
    let total_h = (y - row_gap + pad).max(120.0);

    let name_to_ix: HashMap<&str, usize> = diagram
        .classes
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();

    let fill_hex = DiagramPalette::hex(palette.node_fill);
    let alt_hex = DiagramPalette::hex(palette.node_alt_fill);
    let border_hex = DiagramPalette::hex(palette.border);
    let accent_hex = DiagramPalette::hex(palette.accent);
    let fg_hex = DiagramPalette::hex(palette.fg);
    let muted_hex = DiagramPalette::hex(palette.muted_fg);

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"##
    );

    // Draw relations behind class boxes.
    for rel in &diagram.relations {
        let (Some(&u), Some(&v)) = (
            name_to_ix.get(rel.from.as_str()),
            name_to_ix.get(rel.to.as_str()),
        ) else {
            continue;
        };
        let (ux, uy) = positions[u];
        let (uw, uh) = box_sizes[u];
        let (vx, vy) = positions[v];
        let (vw, vh) = box_sizes[v];
        let (sx, sy) = (ux + uw * 0.5, uy + uh * 0.5);
        let (ex, ey) = (vx + vw * 0.5, vy + vh * 0.5);
        let dash = if rel.dashed {
            r##" stroke-dasharray="5,4""##
        } else {
            ""
        };
        let _ = write!(
            svg,
            r##"<line x1="{sx:.1}" y1="{sy:.1}" x2="{ex:.1}" y2="{ey:.1}" stroke="{muted_hex}" stroke-width="1.4"{dash}/>"##
        );
        let mid_label = match (&rel.label, rel.marker.is_empty()) {
            (Some(l), false) => Some(format!("{} {l}", rel.marker)),
            (Some(l), true) => Some(l.clone()),
            (None, false) => Some(rel.marker.to_string()),
            (None, true) => None,
        };
        if let Some(lbl) = mid_label {
            let mx = (sx + ex) * 0.5;
            let my = (sy + ey) * 0.5;
            let lw = estimate_text_width(&lbl, 10.5) + 10.0;
            let _ = write!(
                svg,
                r##"<rect x="{:.1}" y="{:.1}" width="{lw:.1}" height="17" rx="4" fill="{alt_hex}" stroke="{border_hex}" stroke-width="1"/>"##,
                mx - lw * 0.5,
                my - 8.5
            );
            let _ = write!(
                svg,
                r##"<text x="{mx:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="10.5" fill="{fg_hex}">{}</text>"##,
                my + 3.5,
                escape_xml(&lbl)
            );
        }
    }

    // Draw class boxes.
    for (ix, cls) in diagram.classes.iter().enumerate() {
        let (x, y) = positions[ix];
        let (w, h) = box_sizes[ix];
        let header_h = if cls.stereotype.is_some() { 44.0 } else { 30.0 };
        let _ = write!(
            svg,
            r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6" fill="{fill_hex}" stroke="{accent_hex}" stroke-width="1.5"/>"##
        );
        let _ = write!(
            svg,
            r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{header_h:.1}" rx="6" fill="{alt_hex}"/>"##
        );
        if let Some(st) = &cls.stereotype {
            let _ = write!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="10" fill="{muted_hex}">{}</text>"##,
                x + w * 0.5,
                y + 15.0,
                escape_xml(st)
            );
            let _ = write!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="12.5" font-weight="600" fill="{fg_hex}">{}</text>"##,
                x + w * 0.5,
                y + 33.0,
                escape_xml(&cls.name)
            );
        } else {
            let _ = write!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="12.5" font-weight="600" fill="{fg_hex}">{}</text>"##,
                x + w * 0.5,
                y + 20.0,
                escape_xml(&cls.name)
            );
        }

        let mut cursor_y = y + header_h;
        if !cls.fields.is_empty() {
            let _ = write!(
                svg,
                r##"<line x1="{x:.1}" y1="{cursor_y:.1}" x2="{:.1}" y2="{cursor_y:.1}" stroke="{border_hex}" stroke-width="1"/>"##,
                x + w
            );
            cursor_y += 6.0;
            for field in &cls.fields {
                cursor_y += line_h - 4.0;
                let _ = write!(
                    svg,
                    r##"<text x="{:.1}" y="{cursor_y:.1}" font-family="IBM Plex Sans, sans-serif" font-size="11" fill="{fg_hex}">{}</text>"##,
                    x + 10.0,
                    escape_xml(field)
                );
                cursor_y += 4.0;
            }
            cursor_y += 6.0;
        }
        if !cls.methods.is_empty() {
            let _ = write!(
                svg,
                r##"<line x1="{x:.1}" y1="{cursor_y:.1}" x2="{:.1}" y2="{cursor_y:.1}" stroke="{border_hex}" stroke-width="1"/>"##,
                x + w
            );
            cursor_y += 6.0;
            for method in &cls.methods {
                cursor_y += line_h - 4.0;
                let _ = write!(
                    svg,
                    r##"<text x="{:.1}" y="{cursor_y:.1}" font-family="IBM Plex Sans, sans-serif" font-size="11" fill="{fg_hex}">{}</text>"##,
                    x + 10.0,
                    escape_xml(method)
                );
                cursor_y += 4.0;
            }
        }
    }

    svg.push_str("</svg>");
    (svg, total_w, total_h)
}

fn render_er_svg(er: &ErDiagram, palette: &DiagramPalette) -> (String, f32, f32) {
    let cls = ClassDiagram {
        classes: er
            .entities
            .iter()
            .map(|entity| ClassBox {
                name: entity.name.clone(),
                stereotype: None,
                fields: entity.attributes.clone(),
                methods: Vec::new(),
            })
            .collect(),
        relations: er
            .relations
            .iter()
            .map(|rel| ClassRelation {
                from: rel.from.clone(),
                to: rel.to.clone(),
                label: Some(if rel.label.is_empty() {
                    rel.cardinality.clone()
                } else {
                    format!("{} ({})", rel.label, rel.cardinality)
                }),
                dashed: false,
                marker: "",
            })
            .collect(),
    };
    render_class_svg(&cls, palette)
}

fn render_pie_svg(pie: &PieDiagram, palette: &DiagramPalette) -> (String, f32, f32) {
    let total: f64 = pie.slices.iter().map(|s| s.value).sum();
    let title_h = if pie.title.is_some() {
        30.0_f32
    } else {
        10.0_f32
    };
    let radius = 78.0_f32;
    let cx = 28.0 + radius;
    let cy = title_h + 14.0 + radius;
    let legend_x = cx + radius + 34.0;
    let max_label_w = pie
        .slices
        .iter()
        .map(|s| estimate_text_width(&format!("{} (100.0%)", s.label), 12.0))
        .fold(100.0_f32, f32::max);
    let total_w = (legend_x + max_label_w + 36.0).max(340.0);
    let legend_h = pie.slices.len() as f32 * 24.0;
    let total_h = (cy + radius + 24.0).max(title_h + legend_h + 36.0);

    let fg_hex = DiagramPalette::hex(palette.fg);
    let bg_hex = DiagramPalette::hex(palette.bg);

    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"##
    );

    if let Some(title) = &pie.title {
        let _ = write!(
            svg,
            r##"<text x="{:.1}" y="22" text-anchor="middle" font-family="IBM Plex Sans, sans-serif" font-size="13.5" font-weight="600" fill="{fg_hex}">{}</text>"##,
            total_w * 0.5,
            escape_xml(title)
        );
    }

    let mut angle = -PI * 0.5;
    for (ix, slice) in pie.slices.iter().enumerate() {
        let fraction = (slice.value / total.max(f64::EPSILON)) as f32;
        let sweep = fraction * 2.0 * PI;
        let color_hex = DiagramPalette::hex(palette.series[ix % palette.series.len()]);
        if pie.slices.len() == 1 || fraction >= 0.999 {
            let _ = write!(
                svg,
                r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="{radius:.1}" fill="{color_hex}" stroke="{bg_hex}" stroke-width="1.5"/>"##
            );
        } else {
            let x1 = cx + radius * angle.cos();
            let y1 = cy + radius * angle.sin();
            let next_angle = angle + sweep;
            let x2 = cx + radius * next_angle.cos();
            let y2 = cy + radius * next_angle.sin();
            let large_arc = if sweep > PI { 1 } else { 0 };
            let _ = write!(
                svg,
                r##"<path d="M {cx:.1} {cy:.1} L {x1:.1} {y1:.1} A {radius:.1} {radius:.1} 0 {large_arc} 1 {x2:.1} {y2:.1} Z" fill="{color_hex}" stroke="{bg_hex}" stroke-width="1.5"/>"##
            );
            angle = next_angle;
        }

        let ly = title_h + 24.0 + ix as f32 * 24.0;
        let _ = write!(
            svg,
            r##"<rect x="{legend_x:.1}" y="{:.1}" width="12" height="12" rx="3" fill="{color_hex}"/>"##,
            ly - 10.0
        );
        let pct = fraction * 100.0;
        let _ = write!(
            svg,
            r##"<text x="{:.1}" y="{ly:.1}" font-family="IBM Plex Sans, sans-serif" font-size="12" fill="{fg_hex}">{} ({pct:.1}%)</text>"##,
            legend_x + 18.0,
            escape_xml(&slice.label)
        );
    }

    svg.push_str("</svg>");
    (svg, total_w, total_h)
}

fn draw_arrowhead(svg: &mut String, from_x: f32, from_y: f32, to_x: f32, to_y: f32, color: &str) {
    let dx = to_x - from_x;
    let dy = to_y - from_y;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 1.0 {
        return;
    }
    let ux = dx / dist;
    let uy = dy / dist;
    let len = 8.0_f32;
    let half_w = 4.2_f32;
    let bx = to_x - ux * len;
    let by = to_y - uy * len;
    let p1x = bx - uy * half_w;
    let p1y = by + ux * half_w;
    let p2x = bx + uy * half_w;
    let p2y = by - ux * half_w;
    let _ = write!(
        svg,
        r##"<polygon points="{to_x:.1},{to_y:.1} {p1x:.1},{p1y:.1} {p2x:.1},{p2y:.1}" fill="{color}"/>"##
    );
}

fn estimate_text_width(text: &str, font_size: f32) -> f32 {
    text.chars()
        .map(|ch| {
            if ch.is_ascii() {
                font_size * 0.58
            } else {
                font_size * 1.02
            }
        })
        .sum()
}

fn strip_quotes(s: &str) -> &str {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

fn split_ascii_case_insensitive<'a>(haystack: &'a str, needle: &str) -> Option<(&'a str, &'a str)> {
    let lower = haystack.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    let pos = lower.find(&needle_lower)?;
    Some((&haystack[..pos], &haystack[pos + needle.len()..]))
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> DiagramPalette {
        DiagramPalette {
            is_dark: true,
            bg: [24, 24, 27],
            node_fill: [39, 39, 42],
            node_alt_fill: [52, 52, 58],
            border: [82, 82, 91],
            accent: [96, 165, 250],
            fg: [244, 244, 245],
            muted_fg: [161, 161, 170],
            series: [
                [96, 165, 250],
                [52, 211, 153],
                [251, 191, 36],
                [248, 113, 113],
                [192, 132, 252],
                [56, 189, 248],
            ],
        }
    }

    #[test]
    fn parses_and_rasterizes_mermaid_flowchart_sequence_and_pie() {
        let flow = parse_mermaid(
            "flowchart LR\n  A[用户输入] --> B{校验}\n  B -->|通过| C([执行])\n  B -.->|失败| D[重试]",
        )
        .expect("flowchart parses");
        let (svg, w, h) = render_diagram_svg(&flow, &test_palette());
        assert!(svg.contains("<svg") && svg.contains("用户输入"));
        assert!(rasterize_svg_to_render_image(&svg, w, h).is_some());

        let seq = parse_mermaid(
            "sequenceDiagram\n  participant U as User\n  participant A as Agent\n  U->>A: Prompt\n  A-->>U: Stream reply",
        )
        .expect("sequence parses");
        let (svg, w, h) = render_diagram_svg(&seq, &test_palette());
        assert!(svg.contains("Stream reply"));
        assert!(rasterize_svg_to_render_image(&svg, w, h).is_some());

        let pie =
            parse_mermaid("pie title Stack\n  \"Rust\" : 80\n  \"TS\" : 20").expect("pie parses");
        let (svg, w, h) = render_diagram_svg(&pie, &test_palette());
        assert!(svg.contains("80.0%"));
        assert!(rasterize_svg_to_render_image(&svg, w, h).is_some());
    }

    #[test]
    fn parses_plantuml_class_and_sequence_diagrams() {
        let cls = parse_plantuml(
            "@startuml\nclass Runtime {\n  +sessions: Vec\n  +run()\n}\ninterface Client {\n  +render()\n}\nRuntime <|-- Client : serves\n@enduml",
        )
        .expect("plantuml class parses");
        let (svg, w, h) = render_diagram_svg(&cls, &test_palette());
        assert!(svg.contains("Runtime") && svg.contains("«interface»"));
        assert!(rasterize_svg_to_render_image(&svg, w, h).is_some());

        let seq = parse_plantuml("@startuml\nAlice -> Bob: Hello\nBob --> Alice: World\n@enduml")
            .expect("plantuml sequence parses");
        assert!(matches!(seq, Diagram::Sequence(_)));
    }

    #[test]
    fn declines_unrecognized_diagram_so_code_block_fallback_applies() {
        assert!(parse_mermaid("unknownDiagramType\n  foo bar").is_none());
        assert!(parse_plantuml("@startuml\n@enduml").is_none());
    }

    #[test]
    fn standalone_diagram_renders_svg_image_and_png_bytes() {
        assert_eq!(
            StandaloneDiagramEngine::for_path("arch/flow.mmd"),
            Some(StandaloneDiagramEngine::Mermaid)
        );
        assert_eq!(
            StandaloneDiagramEngine::for_path("arch/flow.MERMAID"),
            Some(StandaloneDiagramEngine::Mermaid)
        );
        assert_eq!(
            StandaloneDiagramEngine::for_path("seq/api.puml"),
            Some(StandaloneDiagramEngine::PlantUml)
        );
        assert_eq!(
            StandaloneDiagramEngine::for_path("seq/api.plantuml"),
            Some(StandaloneDiagramEngine::PlantUml)
        );
        assert_eq!(StandaloneDiagramEngine::for_path("README.md"), None);

        let palette = test_palette();
        let rendered = render_standalone_diagram_with_palette(
            StandaloneDiagramEngine::Mermaid,
            "flowchart LR\n  A[Client] --> B[Runtime]",
            &palette,
        )
        .expect("standalone mermaid renders");
        assert_eq!(rendered.kind_label, "Flowchart");
        assert!(rendered.svg.contains("Runtime"));
        let png = rasterize_svg_to_png_bytes(
            &rendered.svg,
            rendered.logical_width,
            rendered.logical_height,
        )
        .expect("png export succeeds");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        let err = render_standalone_diagram_with_palette(
            StandaloneDiagramEngine::Mermaid,
            "notADiagram\n  foo",
            &palette,
        )
        .err()
        .expect("invalid mermaid returns diagnostic error");
        assert!(err.contains("Mermaid"));
    }

    #[test]
    fn render_diagram_cached_recovers_from_poisoned_mutex() {
        let cache = diagram_cache();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            panic!("intentional poison for diagram cache recovery test");
        }));
        assert!(cache.is_poisoned());

        let raw = "flowchart LR\n  A[Poison] --> B[Recovered]";
        let diagram = parse_mermaid(raw).expect("flowchart parses");
        let palette = test_palette();
        let first = render_diagram_cached(raw, &diagram, &palette)
            .expect("diagram should render after cache poison");
        let second = render_diagram_cached(raw, &diagram, &palette)
            .expect("cached diagram should resolve after poison");
        assert!(Arc::ptr_eq(&first.image, &second.image));
    }
}
