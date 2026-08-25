//! `engine-wasm`: `wasm-bindgen` bindings over the pure/CPU engine crates
//! (`ir`+`lower`+`typography`+`renderer`+`expr`) for the browser editor's first slice —
//! render into a `<canvas>` + click-to-select elements. NO `rive-bake`/ffmpeg (native-only,
//! excluded so this crate stays `wasm32-unknown-unknown`-safe).
//!
//! API (see the design spec:
//! `projects/mintube/docs/superpowers/specs/2026-07-22-engine-wasm-canvas-selectability.md`):
//! - `Engine::new(composition_json, font_bytes, w, h, fps)` — parse the Composition, load the
//!   font, `lower` ONCE into a parametric `Scene` (never re-lowered per frame).
//! - `Engine::render(frame) -> Vec<u8>` — straight-alpha RGBA8 pixels (`w*h*4`), ready for
//!   `ImageData` (tiny-skia's `Pixmap` is premultiplied; canvas wants straight alpha).
//! - `Engine::selectables(frame) -> String` — JSON array of `{id,x,y,w,h}` screen-space
//!   bboxes for every id-tagged `Group` (the camera `"block"` Group and each `"run:{i}"`
//!   Group `lower::text` tags), for click hit-testing + drawing a selection box.

use expr::Val;
use ir::comp::CompNode;
use ir::scene::{Node, Scene, Seg, Xform};
use lower::FontSet;
use renderer::{render_scene_with_media, MediaMap};
use serde::Serialize;
use tiny_skia::{Pixmap, Point, Transform};
use typography::font::Font;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Engine {
    comp: CompNode,   // the authored document — edits mutate this, then re-lower
    fonts: FontSet,
    w: u32,
    h: u32,
    fps: f32,
    scene: Scene,     // derived (lowered) from `comp`; re-built on every edit
    media: MediaMap,  // uri -> decoded pixels, for `Node::Image` (e.g. a user-uploaded photo)
}

/// Decode PNG/JPEG bytes (sniffed by magic number) into a `Pixmap` — the `Node::Image`
/// media-map value. Mirrors `cli::serve::decode_image`; duplicated rather than shared since
/// the two crates target different platforms (native vs. `wasm32-unknown-unknown`).
fn decode_image_bytes(bytes: &[u8]) -> Result<Pixmap, String> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Pixmap::decode_png(bytes).map_err(|e| format!("png: {e}"))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut dec = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        let px = dec.decode().map_err(|e| format!("jpeg: {e}"))?;
        let info = dec.info().ok_or("jpeg: no info")?;
        let (w, h) = (info.width as u32, info.height as u32);
        let mut pm = Pixmap::new(w, h).ok_or("jpeg: bad dims")?;
        let dst = pm.pixels_mut();
        match info.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => {
                for (i, p) in dst.iter_mut().enumerate() {
                    let (r, g, b) = (px[i * 3], px[i * 3 + 1], px[i * 3 + 2]);
                    *p = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, 255).unwrap();
                }
            }
            jpeg_decoder::PixelFormat::L8 => {
                for (i, p) in dst.iter_mut().enumerate() {
                    let v = px[i];
                    *p = tiny_skia::PremultipliedColorU8::from_rgba(v, v, v, 255).unwrap();
                }
            }
            other => return Err(format!("jpeg: unsupported pixel format {other:?}")),
        }
        Ok(pm)
    } else {
        Err("unrecognized image (not PNG/JPEG)".into())
    }
}

/// First `TextBlock` in the Composition tree (edits target it — the common single-block case).
fn first_textblock_mut(n: &mut CompNode) -> Option<&mut ir::comp::TextBlock> {
    match n {
        CompNode::Block(b) => Some(b.as_mut()),
        CompNode::Group(g) => g.children.iter_mut().find_map(first_textblock_mut),
        CompNode::Captions(_) | CompNode::Leaf(_) => None,
    }
}

/// Bake a Composition → a fully-lowered Scene JSON (the "composition → scene" step, run in
/// WASM). `fonts_json` is a `{ name: base64-TTF }` map — the `FontSet` a Composition's text nodes
/// pick from (`lower` falls back to the `"default"` face when a run names none). `audio_json` is
/// the audio timeline (a `[AudioTrack]` array) — refs pass through to `Scene.audio` unchanged
/// (resolved from the media map at render, like image `uri`s). All text becomes glyph-outline
/// `Path`s here, so the downstream renderer needs NO font.
#[wasm_bindgen]
pub fn bake(composition_json: &str, fonts_json: &str, audio_json: &str, w: u32, h: u32, fps: f32, bg: &str) -> String {
    use base64::Engine as _;
    let comp: CompNode = serde_json::from_str(composition_json)
        .unwrap_or_else(|e| panic!("engine-wasm bake: failed to parse composition JSON: {e}"));
    let font_map: std::collections::HashMap<String, String> = serde_json::from_str(fonts_json)
        .unwrap_or_else(|e| panic!("engine-wasm bake: failed to parse fonts JSON: {e}"));
    let audio: Vec<ir::scene::AudioTrack> = if audio_json.trim().is_empty() {
        vec![]
    } else {
        serde_json::from_str(audio_json).unwrap_or_else(|e| panic!("engine-wasm bake: failed to parse audio JSON: {e}"))
    };
    let mut fonts = FontSet::new();
    for (name, b64) in &font_map {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .unwrap_or_else(|e| panic!("engine-wasm bake: base64 font {name}: {e}"));
        let font = Font::load(&bytes).unwrap_or_else(|| panic!("engine-wasm bake: font load {name}"));
        fonts.insert(name.clone(), font);
    }
    let root: Node = lower::lower(&comp, &fonts, fps, w as f32, h as f32);
    // total video length = the furthest audio region end or caption chunk end (visual-track metadata)
    let audio_end = audio
        .iter()
        .flat_map(|t| t.regions.iter())
        .map(|r| r.start + r.duration.unwrap_or(0.0))
        .fold(0.0_f32, f32::max);
    let visual = lower::build_visual_tracks(&comp, audio_end);
    let scene = Scene { fps, width: w, height: h, bg: bg.to_string(), root, audio, visual };
    serde_json::to_string(&scene).unwrap_or_else(|e| panic!("engine-wasm bake: serialize Scene: {e}"))
}

/// Inline demo Composition for `Engine::demo` (decoupled from `cli`).
fn demo_comp() -> CompNode {
    use ir::comp::{Anim, AnimTarget, TextBlock, TextBlockType, TextRun};
    let fade = |st: f32| Anim {
        target: AnimTarget::Word,
        preset: "fadeUp".to_string(),
        origin: "baseline".to_string(),
        stagger: Some(st),
    };
    let run = |t: &str, sc: &str, fill: &str| TextRun {
        text: t.to_string(),
        size_class: sc.to_string(),
        fill: Some(fill.to_string()),
        anims: vec![fade(6.0)],
        t_in: 0.0,
    };
    CompNode::Block(Box::new(TextBlock {
        _t: TextBlockType::TextBlock,
        justify: false,
        block_width: 900.0,
        camera: None,
        runs: vec![
            run("Tôi", "med", "#FFFFFF"),
            run("phát", "big", "#FFD23F"),
            run("hiện", "huge", "#1AD67D"),
        ],
    }))
}

impl Engine {
    /// Lower `comp` with `font_bytes` into a fresh Engine (comp kept for editing).
    fn build(comp: CompNode, font_bytes: &[u8], w: u32, h: u32, fps: f32) -> Engine {
        let font = Font::load(font_bytes).unwrap_or_else(|| panic!("engine-wasm: font load"));
        let mut fonts = FontSet::new();
        fonts.insert("default".to_string(), font);
        let root: Node = lower::lower(&comp, &fonts, fps, w as f32, h as f32);
        let scene = Scene { fps, width: w, height: h, bg: "#000000".to_string(), root, audio: vec![], visual: vec![] };
        Engine { comp, fonts, w, h, fps, scene, media: MediaMap::new() }
    }

    /// Re-lower `self.comp` → `self.scene` after an edit.
    fn relower(&mut self) {
        let root = lower::lower(&self.comp, &self.fonts, self.fps, self.w as f32, self.h as f32);
        self.scene = Scene { fps: self.fps, width: self.w, height: self.h, bg: "#000000".to_string(), root, audio: vec![], visual: vec![] };
    }
}

#[wasm_bindgen]
impl Engine {
    /// Parse `composition_json` (an `ir::comp::CompNode`), load `font_bytes` as the
    /// `"default"` font, and lower ONCE into a parametric `Scene` sized `w x h` at `fps`.
    /// Returns `Err` (a JS `Error`, catchable with `try`/`catch`) on invalid JSON instead of
    /// panicking, since `composition_json` is expected to come from user-authored input.
    #[wasm_bindgen(constructor)]
    pub fn new(composition_json: &str, font_bytes: &[u8], w: u32, h: u32, fps: f32) -> Result<Engine, JsValue> {
        let comp: CompNode = serde_json::from_str(composition_json)
            .map_err(|e| JsValue::from_str(&format!("invalid composition JSON: {e}")))?;
        Ok(Engine::build(comp, font_bytes, w, h, fps))
    }

    /// Bootstrap demo ("Tôi phát hiện", word-fadeUp) built in Rust — gets pixels on the canvas
    /// without a JSON author. The real path is `new(json, font)`.
    pub fn demo(font_bytes: &[u8], w: u32, h: u32, fps: f32) -> Engine {
        Engine::build(demo_comp(), font_bytes, w, h, fps)
    }

    /// Render `frame` and return straight-alpha RGBA8 pixels (`width*height*4` bytes), ready
    /// to wrap in a JS `ImageData` (`tiny_skia::Pixmap::data()` is premultiplied; un-premultiply
    /// so the canvas doesn't double-darken translucent pixels).
    pub fn render(&self, frame: f32) -> Vec<u8> {
        let pm = render_scene_with_media(&self.scene, frame, &self.media);
        let mut out = pm.data().to_vec();
        for px in out.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a > 0 && a < 255 {
                for c in px.iter_mut().take(3) {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        out
    }

    /// Screen-space bboxes of every id-tagged `Group` at `frame`, as a JSON array of
    /// `{id, x, y, w, h}`. Walks the Scene composing each `Group`'s transform chain (mirrors
    /// `renderer::compose`) and unions its descendants' drawable-geometry extents.
    pub fn selectables(&self, frame: f32) -> String {
        let mut out: Vec<Selectable> = Vec::new();
        collect_selectables(&self.scene.root, Transform::identity(), frame, self.fps, &mut out);
        serde_json::to_string(&out).unwrap_or_else(|e| panic!("engine-wasm: failed to serialize selectables: {e}"))
    }

    /// Decode PNG/JPEG `bytes` and register them under `uri` for `Node::Image` lookups (e.g. a
    /// user-uploaded photo referenced by the composition as `{"type":"image","uri":"bg",...}`).
    /// No re-lower needed — media is resolved by uri at render time, not baked into the Scene.
    /// Errors (bad/unsupported bytes) are a catchable JS error rather than a panic.
    pub fn set_image(&mut self, uri: String, bytes: &[u8]) -> Result<(), JsValue> {
        let pixmap = decode_image_bytes(bytes).map_err(|e| JsValue::from_str(&e))?;
        self.media.insert(uri, pixmap);
        Ok(())
    }

    // ---- edit API: mutate the Composition, then re-lower (live update) --------------------

    /// Set run `run`'s fill to a hex string like "#1AD67D".
    pub fn set_run_fill(&mut self, run: usize, hex: String) {
        if let Some(tb) = first_textblock_mut(&mut self.comp) {
            if let Some(r) = tb.runs.get_mut(run) {
                r.fill = Some(hex);
            }
        }
        self.relower();
    }

    /// Set run `run`'s size class: "small" | "med" | "big" | "huge".
    pub fn set_run_size(&mut self, run: usize, size_class: String) {
        if let Some(tb) = first_textblock_mut(&mut self.comp) {
            if let Some(r) = tb.runs.get_mut(run) {
                r.size_class = size_class;
            }
        }
        self.relower();
    }

    /// Set run `run`'s (word-target) entrance preset: "fadeUp"|"fadeIn"|"slideUp"|"zoomIn"|"backInUp".
    pub fn set_run_preset(&mut self, run: usize, preset: String) {
        use ir::comp::{Anim, AnimTarget};
        if let Some(tb) = first_textblock_mut(&mut self.comp) {
            if let Some(r) = tb.runs.get_mut(run) {
                if let Some(a) = r.anims.first_mut() {
                    a.preset = preset;
                } else {
                    r.anims.push(Anim { target: AnimTarget::Word, preset, origin: "baseline".to_string(), stagger: Some(6.0) });
                }
            }
        }
        self.relower();
    }

    /// Set run `run`'s text.
    pub fn set_run_text(&mut self, run: usize, text: String) {
        if let Some(tb) = first_textblock_mut(&mut self.comp) {
            if let Some(r) = tb.runs.get_mut(run) {
                r.text = text;
            }
        }
        self.relower();
    }

    /// Export the (edited) Composition as JSON — this stage's output.
    pub fn composition_json(&self) -> String {
        serde_json::to_string(&self.comp).unwrap_or_else(|e| panic!("engine-wasm: serialize composition: {e}"))
    }
}

#[derive(Serialize)]
struct Selectable {
    id: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Compose `parent` with this node's own `Xform` at `(frame, fps)` — an exact port of
/// `renderer::compose` (private to that crate), since `selectables` needs the identical
/// transform-chain math to line up bboxes with what actually gets painted.
fn compose(parent: Transform, x: &Option<Xform>, frame: f32, fps: f32) -> Transform {
    match x {
        None => parent,
        Some(x) => {
            let e = |v: &Val| expr::eval(v, frame, fps);
            let local = Transform::from_translate(e(&x.tx), e(&x.ty)).pre_rotate(e(&x.rot)).pre_scale(e(&x.sx), e(&x.sy));
            parent.pre_concat(local)
        }
    }
}

fn transform_point(t: Transform, x: f32, y: f32) -> (f32, f32) {
    let mut p = Point::from_xy(x, y);
    t.map_point(&mut p);
    (p.x, p.y)
}

fn push_pt(acc: &mut Option<(f32, f32, f32, f32)>, (x, y): (f32, f32)) {
    *acc = Some(match *acc {
        Some((mnx, mny, mxx, mxy)) => (mnx.min(x), mny.min(y), mxx.max(x), mxy.max(y)),
        None => (x, y, x, y),
    });
}

/// Local-space extreme points of a `Path`'s segments (control points included — a
/// conservative but cheap bound, matching `lower::text::contour_bbox`'s approach).
fn seg_points(segs: &[Seg], frame: f32, fps: f32) -> Vec<(f32, f32)> {
    let ev = |v: &Val| expr::eval(v, frame, fps);
    let mut pts = Vec::new();
    for s in segs {
        match s {
            Seg::Move { x, y } | Seg::Line { x, y } => pts.push((ev(x), ev(y))),
            Seg::Quad { cx, cy, x, y } => {
                pts.push((ev(cx), ev(cy)));
                pts.push((ev(x), ev(y)));
            }
            Seg::Cubic { c1x, c1y, c2x, c2y, x, y } => {
                pts.push((ev(c1x), ev(c1y)));
                pts.push((ev(c2x), ev(c2y)));
                pts.push((ev(x), ev(y)));
            }
            Seg::Close => {}
        }
    }
    pts
}

/// Union the screen-space extents of every drawable descendant of `n` (already composed with
/// `parent`) into `acc`. Recurses through nested `Group`s (composing their own transforms)
/// down to `Path`/`Rect`/`Circle`/`Ellipse` leaves.
fn union_bbox(n: &Node, parent: Transform, frame: f32, fps: f32, acc: &mut Option<(f32, f32, f32, f32)>) {
    let ev = |v: &Val| expr::eval(v, frame, fps);
    match n {
        Node::Group { transform, children, .. } => {
            let t = compose(parent, transform, frame, fps);
            for c in children {
                union_bbox(c, t, frame, fps, acc);
            }
        }
        Node::Path { segs, transform, .. } => {
            let t = compose(parent, transform, frame, fps);
            for (x, y) in seg_points(segs, frame, fps) {
                push_pt(acc, transform_point(t, x, y));
            }
        }
        Node::Rect { x, y, w, h, transform, .. } => {
            let t = compose(parent, transform, frame, fps);
            let (x, y, w, h) = (ev(x), ev(y), ev(w), ev(h));
            for (px, py) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                push_pt(acc, transform_point(t, px, py));
            }
        }
        Node::Circle { cx, cy, rad, transform, .. } => {
            let t = compose(parent, transform, frame, fps);
            let (cx, cy, r) = (ev(cx), ev(cy), ev(rad));
            for (px, py) in [(cx - r, cy - r), (cx + r, cy - r), (cx - r, cy + r), (cx + r, cy + r)] {
                push_pt(acc, transform_point(t, px, py));
            }
        }
        Node::Ellipse { cx, cy, rx, ry, transform, .. } => {
            let t = compose(parent, transform, frame, fps);
            let (cx, cy, rx, ry) = (ev(cx), ev(cy), ev(rx), ev(ry));
            for (px, py) in [(cx - rx, cy - ry), (cx + rx, cy - ry), (cx - rx, cy + ry), (cx + rx, cy + ry)] {
                push_pt(acc, transform_point(t, px, py));
            }
        }
        Node::Image { x, y, w, h, transform, .. } => {
            let t = compose(parent, transform, frame, fps);
            let (x, y, w, h) = (ev(x), ev(y), ev(w), ev(h));
            for (px, py) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                push_pt(acc, transform_point(t, px, py));
            }
        }
    }
}

/// Walk the Scene: for each `Group` with an `id`, compose its own transform, union its
/// children's drawable extents into a bbox, and record `{id, x, y, w, h}`. Recurses into
/// every `Group`'s children regardless of `id` (a `"block"` Group nests `"run:i"` Groups).
fn collect_selectables(n: &Node, parent: Transform, frame: f32, fps: f32, out: &mut Vec<Selectable>) {
    if let Node::Group { transform, children, id, .. } = n {
        let t = compose(parent, transform, frame, fps);
        if let Some(id) = id {
            let mut acc: Option<(f32, f32, f32, f32)> = None;
            for c in children {
                union_bbox(c, t, frame, fps, &mut acc);
            }
            if let Some((mnx, mny, mxx, mxy)) = acc {
                out.push(Selectable { id: id.clone(), x: mnx, y: mny, w: mxx - mnx, h: mxy - mny });
            }
        }
        for c in children {
            collect_selectables(c, t, frame, fps, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 1080;
    const H: u32 = 1920;
    const FPS: f32 = 30.0;

    fn font_bytes() -> Vec<u8> {
        std::fs::read("../typography/assets/BeVietnamPro-Regular.ttf").expect("read test font")
    }

    /// A small Composition: a TextBlock with a word-target `fadeUp` anim, mirroring
    /// `cli::demo_composition` (two runs so we get >=2 `"run:i"` selectables).
    fn demo_composition_json() -> String {
        r##"{
            "type": "textblock",
            "blockWidth": 900.0,
            "runs": [
                {"text": "Tôi", "sizeClass": "med", "fill": "#FFFFFF",
                 "anims": [{"target": "word", "preset": "fadeUp", "origin": "baseline", "stagger": 6.0}]},
                {"text": "phát hiện", "sizeClass": "big", "fill": "#FFD23F",
                 "anims": [{"target": "word", "preset": "fadeUp", "origin": "baseline", "stagger": 6.0}]}
            ]
        }"##
        .to_string()
    }

    #[test]
    fn render_returns_w_times_h_times_4_bytes() {
        let engine = Engine::new(&demo_composition_json(), &font_bytes(), W, H, FPS).unwrap();
        let pixels = engine.render(0.0);
        assert_eq!(pixels.len(), (W * H * 4) as usize);
    }

    #[test]
    fn selectables_parses_to_block_and_run_ids_with_plausible_bboxes() {
        let engine = Engine::new(&demo_composition_json(), &font_bytes(), W, H, FPS).unwrap();
        // frame 30: well past the ~2s(*30fps? no, ENTRANCE_DUR_SEC*fps) word-fade entrance,
        // so both runs have settled ink to bound.
        let json = engine.selectables(30.0);
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("selectables must be valid JSON");
        let arr = parsed.as_array().expect("selectables JSON must be an array");
        assert!(!arr.is_empty(), "expected at least one selectable");

        let ids: Vec<&str> = arr.iter().map(|v| v["id"].as_str().expect("id must be a string")).collect();
        assert!(ids.contains(&"block"), "expected a \"block\" selectable, got {ids:?}");
        assert!(ids.iter().any(|id| id.starts_with("run:")), "expected at least one \"run:i\" selectable, got {ids:?}");

        for item in arr {
            let w = item["w"].as_f64().unwrap();
            let h = item["h"].as_f64().unwrap();
            assert!(w > 0.0 && w < (W as f64) * 2.0, "implausible bbox width: {w}");
            assert!(h > 0.0 && h < (H as f64) * 2.0, "implausible bbox height: {h}");
            let x = item["x"].as_f64().unwrap();
            let y = item["y"].as_f64().unwrap();
            // the block camera-fits into the frame, so its bbox should roughly overlap it
            // (generous margin since a run's own extent needn't be frame-centered).
            assert!(x > -(W as f64) && x < (W as f64) * 2.0, "implausible bbox x: {x}");
            assert!(y > -(H as f64) && y < (H as f64) * 2.0, "implausible bbox y: {y}");
        }
    }

    #[test]
    fn editing_a_run_persists_in_composition_and_still_renders() {
        let mut e = Engine::new(&demo_composition_json(), &font_bytes(), W, H, FPS).unwrap();
        e.set_run_fill(0, "#FF0000".to_string());
        e.set_run_text(0, "XIN".to_string());
        e.set_run_size(0, "huge".to_string());
        let json = e.composition_json();
        assert!(json.contains("#FF0000"), "fill edit must persist: {json}");
        assert!(json.contains("XIN"), "text edit must persist");
        assert!(json.contains("huge"), "size edit must persist");
        // still renders (re-lower succeeded) and produces ink
        let buf = e.render(30.0);
        assert_eq!(buf.len(), (W * H * 4) as usize);
        assert!(buf.chunks_exact(4).any(|p| p[0] > 100 && p[1] < 60 && p[2] < 60), "edited run should render red-ish ink");
    }

    // No native test for the invalid-JSON `Err` path: constructing a `JsValue` outside a real
    // wasm32+JS host aborts the process (wasm-bindgen's JS glue isn't linked on native targets),
    // so that branch is only exercisable from the browser/wasm-bindgen-test, not `cargo test`.

    #[test]
    fn set_image_registers_media_and_render_draws_it() {
        let mut solid_red = Pixmap::new(4, 4).unwrap();
        solid_red.fill(tiny_skia::Color::from_rgba8(220, 20, 20, 255));
        let png = solid_red.encode_png().expect("encode test png");

        let comp = r##"{
            "children": [
                {"type": "image", "x": 0, "y": 0, "w": 1080, "h": 1920, "uri": "bg"},
                {"type": "textblock", "blockWidth": 900.0,
                 "runs": [{"text": "Hi", "sizeClass": "med", "fill": "#FFFFFF"}]}
            ]
        }"##;
        let mut engine = Engine::new(comp, &font_bytes(), W, H, FPS).unwrap();

        // before set_image: "bg" isn't in the media map, so the Image node is a no-op (black bg)
        let before = engine.render(0.0);
        assert!(before.chunks_exact(4).all(|p| !(p[0] > 150 && p[1] < 60 && p[2] < 60)), "no red before set_image");

        engine.set_image("bg".to_string(), &png).expect("valid PNG must decode");
        let after = engine.render(0.0);
        // a corner pixel (away from centered text) should now show the uploaded image's color
        let corner = &after[..4];
        assert!(corner[0] > 150 && corner[1] < 60 && corner[2] < 60, "corner should be red-ish after set_image, got {corner:?}");
    }
}
