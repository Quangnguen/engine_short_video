use std::collections::BTreeMap;

use expr::{v0, v1, Val};
use serde::{Deserialize, Serialize};

/// A resolved pixel post-effect on an isolated layer.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Effect {
    pub kind: String,
    #[serde(default)] pub params: BTreeMap<String, Val>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Version of the serialized Scene format. Missing values read as the initial version.
    #[serde(default = "scene_version")]
    pub version: u32,
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub bg: String,
    pub root: Node,
    /// The audio timeline: a multi-track mix, like a DAW. Each track holds regions (clips placed
    /// on the timeline) and per-track effects. Region `uri`s resolve from the media map exactly
    /// like `Node::Image.uri`. The renderer compiles this to an ffmpeg graph, mixes, and muxes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio: Vec<AudioTrack>,
    /// Visual timeline metadata (the DAW model's visual lanes), emitted at bake alongside `root`.
    /// `root` stays the render source; these are the labelled, time-placed regions an editor shows
    /// (card = one full-length region; captions = one region per phrase chunk). Future work folds
    /// `root` into these so the render draws from tracks directly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visual: Vec<VisualTrack>,
}

fn scene_version() -> u32 { 1 }

#[derive(Debug, PartialEq, Eq)]
pub enum SceneError {
    UnsupportedVersion(u32),
    InvalidDimensions { width: u32, height: u32 },
    InvalidFps,
}

impl std::fmt::Display for SceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(f, "unsupported scene version {version}"),
            Self::InvalidDimensions { width, height } => {
                write!(f, "scene dimensions must be non-zero, got {width}x{height}")
            }
            Self::InvalidFps => write!(f, "scene fps must be finite and greater than zero"),
        }
    }
}

impl std::error::Error for SceneError {}

impl Scene {
    /// Validate the format version and render-critical scene settings before rendering.
    pub fn validate(&self) -> Result<(), SceneError> {
        if self.version != 1 {
            return Err(SceneError::UnsupportedVersion(self.version));
        }
        if self.width == 0 || self.height == 0 {
            return Err(SceneError::InvalidDimensions { width: self.width, height: self.height });
        }
        if !self.fps.is_finite() || self.fps <= 0.0 {
            return Err(SceneError::InvalidFps);
        }
        Ok(())
    }
}

/// A visual timeline lane: ordered regions placed on the shared timeline. `id` names it
/// ("card" | "captions" | …); `order` is the compositing/stack order (lower = back).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct VisualTrack {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub id: Option<String>,
    #[serde(default)] pub order: i32,
    pub regions: Vec<VisualRegion>,
}

/// A clip on a visual lane: placed at `start` for `duration` (None = to end of the video), with an
/// optional human `label` (e.g. the phrase text of a caption chunk).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct VisualRegion {
    #[serde(default)] pub start: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub duration: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub label: Option<String>,
}

/// One audio track: an ordered set of regions summed on a shared timeline, then track `gain` and
/// `effects` (fade/duck/eq/…) applied. `id`/`role` names it ("vo" | "bed" | "sfx" | label).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioTrack {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub id: Option<String>,
    #[serde(default = "v1_f32")] pub gain: f32,
    #[serde(default)] pub mute: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub effects: Vec<AudioEffect>,
    pub regions: Vec<AudioRegion>,
}

/// A clip on a track's timeline: source `uri` trimmed from `offset` for `duration` (None = to end
/// of source), placed at `start` on the timeline, optionally `repeat`-looped to fill `duration`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioRegion {
    pub uri: String,
    #[serde(default)] pub start: f32,        // timeline placement (s)
    #[serde(default, skip_serializing_if = "Option::is_none")] pub duration: Option<f32>, // play length (s)
    #[serde(default)] pub offset: f32,       // in-point into the source (s)
    #[serde(default)] pub repeat: bool,      // loop the source to fill `duration`
    #[serde(default = "v1_f32")] pub gain: f32,
}

/// A per-track audio effect: `kind` ("fade" | "duck" | "eq" | "lowpass" | …) + numeric `params`
/// (e.g. fade → { in, out }; duck → { amount, sidechain }; eq → { freq, gain, width }).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioEffect {
    pub kind: String,
    #[serde(default)] pub params: BTreeMap<String, f32>,
}
fn v1_f32() -> f32 { 1.0 }

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Group {
        #[serde(default, skip_serializing_if = "Option::is_none")] transform: Option<Xform>,
        #[serde(default = "v1")] opacity: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] clip: Option<Vec<Seg>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] blend: Option<String>,
        #[serde(default)] isolate: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")] effects: Vec<Effect>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")] children: Vec<Node>,
        /// Optional stable identity for editor selection (e.g. `"block"`, `"run:{i}"`).
        /// Additive/optional — the renderer's `Group{..}` patterns ignore it via `..`.
        #[serde(default, skip_serializing_if = "Option::is_none")] id: Option<String>,
    },
    Path {
        segs: Vec<Seg>,
        #[serde(default, skip_serializing_if = "Option::is_none")] fill: Option<Fill>,
        #[serde(default, skip_serializing_if = "Option::is_none")] stroke: Option<Stroke>,
        #[serde(default = "v1")] opacity: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] transform: Option<Xform>,
    },
    Rect {
        x: Val, y: Val, w: Val, h: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] r: Option<Val>,
        #[serde(default, skip_serializing_if = "Option::is_none")] fill: Option<Fill>,
        #[serde(default, skip_serializing_if = "Option::is_none")] stroke: Option<Stroke>,
        #[serde(default = "v1")] opacity: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] transform: Option<Xform>,
    },
    Circle {
        cx: Val, cy: Val, rad: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] fill: Option<Fill>,
        #[serde(default, skip_serializing_if = "Option::is_none")] stroke: Option<Stroke>,
        #[serde(default = "v1")] opacity: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] transform: Option<Xform>,
    },
    Ellipse {
        cx: Val, cy: Val, rx: Val, ry: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] fill: Option<Fill>,
        #[serde(default, skip_serializing_if = "Option::is_none")] stroke: Option<Stroke>,
        #[serde(default = "v1")] opacity: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] transform: Option<Xform>,
    },
    /// A raster media layer — the first non-vector Scene node. `uri` REFERENCES the media
    /// (not embedded), resolved to pixels by a media map passed to the renderer (keeps the
    /// renderer pure — no fetch/decode inside it). Image today; a `Video` sibling reuses the
    /// same uri model later (its resolved media is frames, drawn frame-at-`t`).
    /// Drawn scaled into the placed rect (x,y,w,h); `fit` chooses cover/contain/fill.
    Image {
        x: Val, y: Val, w: Val, h: Val,
        uri: String,
        #[serde(default = "fit_cover")] fit: String,
        #[serde(default = "v1")] opacity: Val,
        #[serde(default, skip_serializing_if = "Option::is_none")] transform: Option<Xform>,
    },
}

fn fit_cover() -> String { "cover".to_string() }

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "c", rename_all = "lowercase")]
pub enum Seg {
    Move { x: Val, y: Val },
    Line { x: Val, y: Val },
    Quad { cx: Val, cy: Val, x: Val, y: Val },
    Cubic { c1x: Val, c1y: Val, c2x: Val, c2y: Val, x: Val, y: Val },
    Close,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Xform {
    #[serde(default = "v0")] pub tx: Val,
    #[serde(default = "v0")] pub ty: Val,
    #[serde(default = "v0")] pub rot: Val,
    #[serde(default = "v1")] pub sx: Val,
    #[serde(default = "v1")] pub sy: Val,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum ColorVal { Static(String), Lerp { from: String, to: String, t: Val } }

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct GradStop { pub offset: f32, pub color: String }

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "paint", rename_all = "lowercase")]
pub enum Fill {
    Solid { color: ColorVal },
    Linear { stops: Vec<GradStop>, x1: Val, y1: Val, x2: Val, y2: Val },
    Radial { stops: Vec<GradStop>, cx: Val, cy: Val, r: Val },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub color: ColorVal,
    pub width: f32,
    #[serde(default)] pub cap: String,
    #[serde(default)] pub join: String,
    #[serde(default)] pub dash: Vec<f32>,
    #[serde(default = "v0", rename = "dashOffset")] pub dash_offset: Val,
}
