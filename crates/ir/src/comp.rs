use crate::scene::{Effect, Node, Xform};
use serde::{Deserialize, Serialize};

/// A semantic anchor name (Composition-side) or a resolved 0..1 fraction.
/// Scene-level `Node::Text` is gone (text always lowers to `Path`s), but `lower`
/// still needs a semantic-anchor type to resolve `Anim.origin` / run placement.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Anchor {
    Semantic(String),
    Percent(f32),
}

/// A Composition node: a recursive group, a superset-only text block, or an
/// already render-ready Scene node (a leaf that just needs to be copied through).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum CompNode {
    Group(CompGroup),
    Block(Box<TextBlock>),
    // before Leaf: a Captions comp is `{words:[...], ...}` (required `words` distinguishes it
    // from a Scene `Node`, which is tagged by `type` and has no `words`).
    Captions(CaptionsComp),
    Leaf(Box<Node>),
}

/// TikTok/CapCut karaoke captions as a Composition node: word timings + style. `lower` turns
/// this into the fit-box + per-word glyph `Path`s (see `lower::captions`).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CaptionsComp {
    pub words: Vec<CaptionWord>,
    #[serde(default)] pub style: CaptionStyle,
}

/// One word with its spoken window (seconds).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CaptionWord {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

/// Presentation knobs for captions (mirrors caption_engine.py). `Default` = the Python defaults.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct CaptionStyle {
    pub size: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub block_center: f32,
    pub max_text_w: f32,
    pub radius: f32,
    pub yellow: String,
    pub dark: String,
    pub fade: f32,
    pub max_words: usize,
    pub min_words: usize,
    pub gap_split: f32,
}

impl Default for CaptionStyle {
    fn default() -> Self {
        CaptionStyle {
            size: 64.0,
            pad_x: 42.0,
            pad_y: 22.0,
            block_center: 1500.0,
            max_text_w: 820.0,
            radius: 40.0,
            yellow: "#F7CF52".to_string(),
            dark: "#1B1206".to_string(),
            fade: 0.28,
            max_words: 8,
            min_words: 2,
            gap_split: 0.40,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct CompGroup {
    // NOTE: intentionally *not* `#[serde(default)]` — CompNode is `#[serde(untagged)]`,
    // and requiring `children` is what lets a plain `Node::Path`/`Node::Rect`/… (no
    // `children` key) fail this variant and fall through to `Leaf` instead.
    pub children: Vec<CompNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub transform: Option<Xform>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub blend: Option<String>,
    #[serde(default)] pub isolate: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub effects: Vec<Effect>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TextBlock {
    #[serde(rename = "type")] pub _t: TextBlockType,
    #[serde(default)] pub justify: bool,
    #[serde(rename = "blockWidth")] pub block_width: f32,
    pub runs: Vec<TextRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub camera: Option<CameraFit>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "lowercase")]
pub enum TextBlockType { TextBlock }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TextRun {
    pub text: String,
    #[serde(rename = "sizeClass")] pub size_class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub fill: Option<String>,
    #[serde(default)] pub anims: Vec<Anim>,
    #[serde(default = "t0")] pub t_in: f32,
}
fn t0() -> f32 { 0.0 }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Anim {
    pub target: AnimTarget,
    pub preset: String,
    #[serde(default = "origin_baseline")] pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub stagger: Option<f32>,
}
fn origin_baseline() -> String { "baseline".to_string() }

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "lowercase")]
pub enum AnimTarget { Block, Line, Word, Char }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CameraFit {
    #[serde(default)] pub pad: f32,
    #[serde(default = "ease_default")] pub ease: String,
    /// Caption placement: instead of filling the frame, scale the block so its ink width is
    /// `max_w_frac * frame_w` (never enlarging past scale 1.0) and anchor it on-screen. When
    /// `None`, the block fills the frame (hero-text behavior).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub max_w_frac: Option<f32>,
    /// Vertical anchor when `max_w_frac` is set: "bottom" (default) | "center" | "top".
    #[serde(default = "anchor_default")] pub anchor: String,
}
fn anchor_default() -> String { "bottom".to_string() }
fn ease_default() -> String { "easeout".to_string() }
