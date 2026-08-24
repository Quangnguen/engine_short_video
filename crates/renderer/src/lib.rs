//! `renderer`: `ir::scene::Scene` -> `tiny_skia::Pixmap`. Ported from
//! `projects/mintube/poc/render-poc/renderer/src/lib.rs`, adapted to consume the engine's
//! `ir::scene` + `expr` crates. CPU-only, deterministic, no file/env access (WASM-safe).
//!
//! `Node::Group{transform,opacity,clip,children}` + `Path/Rect/Circle/Ellipse` render
//! directly. `blend`/`isolate`/`effects` on `Group`: when `isolate` is true or `effects`
//! is non-empty, children render into their own offscreen `Pixmap`, each `Effect` runs
//! (via the `effects` crate) on that buffer in list order, then the buffer composites
//! back onto the parent with the group's `blend` mode and inherited opacity — see
//! `apply_effects_and_composite` below.

pub mod draw;

use std::collections::HashMap;

use ir::scene::{Effect, Node, Scene, Xform};
use tiny_skia::{BlendMode, Mask, Pixmap, PixmapPaint, Transform};

/// Resolved media for `Node::Image` (uri → decoded pixmap). Built OUTSIDE the renderer
/// (the daemon fetches/decodes) and passed in, so the renderer stays pure/deterministic.
pub type MediaMap = HashMap<String, Pixmap>;

/// Errors returned by the caller-owned output-buffer API.
#[derive(Debug, PartialEq, Eq)]
pub enum RenderError {
    OutputBufferSize { expected: usize, actual: usize },
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutputBufferSize { expected, actual } => {
                write!(f, "output buffer has {actual} bytes; expected {expected}")
            }
        }
    }
}

impl std::error::Error for RenderError {}

/// Map `Group.blend` (a loose string, since it's authored/serialized IR) to a tiny-skia
/// `BlendMode`. `None` and the unrecognized-string case both fall back to `SourceOver`
/// (plain alpha compositing) rather than panicking on authoring typos.
fn blend_mode(blend: &Option<String>) -> BlendMode {
    match blend.as_deref() {
        None | Some("normal") => BlendMode::SourceOver,
        Some("screen") => BlendMode::Screen,
        Some("add") => BlendMode::Plus,
        Some("multiply") => BlendMode::Multiply,
        Some(_) => BlendMode::SourceOver,
    }
}

/// Look up `key` in `effect.params`, `expr::eval`ing it at `(frame, fps)` if present;
/// otherwise return `default`. Centralizes the per-effect default-param policy (see each
/// `apply` arm below for the specific defaults chosen).
fn param(effect: &Effect, key: &str, default: f32, frame: f32, fps: f32) -> f32 {
    effect.params.get(key).map(|v| expr::eval(v, frame, fps)).unwrap_or(default)
}

/// Run every `Effect` in `effects` (in order) on `pixmap`'s pixel buffer, evaluating each
/// effect's params at `(frame, fps)`. Per-kind defaults for missing params (documented at
/// each call site since the IR doesn't carry defaults):
/// - `blur`: `radius` = 4.0
/// - `glow`: `radius` = 8.0, `intensity` = 1.0, `threshold` = 0.0
/// - `glitch`: `intensity` = 0.0 (a safe no-op default), `seed` = current `frame` (as an
///   integer) — matches the spec's "seed (default = frame)"
/// - `chromatic`: `amount` = 2.0
///
/// Unknown `effect.kind` values are silently skipped (forward-compatible with future
/// authored effect kinds this renderer version doesn't know about yet).
fn apply_effects(pixmap: &mut Pixmap, effects: &[Effect], frame: f32, fps: f32) {
    let w = pixmap.width() as usize;
    let h = pixmap.height() as usize;
    let data = pixmap.data_mut();
    for effect in effects {
        match effect.kind.as_str() {
            "blur" => {
                let radius = param(effect, "radius", 4.0, frame, fps);
                effects::blur(data, w, h, radius);
            }
            "glow" => {
                let radius = param(effect, "radius", 8.0, frame, fps);
                let intensity = param(effect, "intensity", 1.0, frame, fps);
                let threshold = param(effect, "threshold", 0.0, frame, fps);
                effects::glow(data, w, h, radius, intensity, threshold);
            }
            "glitch" => {
                let intensity = param(effect, "intensity", 0.0, frame, fps);
                let seed = param(effect, "seed", frame, frame, fps).round() as u32;
                effects::glitch(data, w, h, intensity, seed);
            }
            "chromatic" => {
                let amount = param(effect, "amount", 2.0, frame, fps);
                effects::chromatic(data, w, h, amount);
            }
            _ => {} // unrecognized effect kind: no-op, forward-compatible
        }
    }
}

/// Render `scene` at `frame` into a fresh `Pixmap`. Deterministic: same `(scene, frame)`
/// always produces byte-identical output.
pub fn render_scene(scene: &Scene, frame: f32) -> Pixmap {
    render_scene_with_media(scene, frame, &MediaMap::new())
}

/// Render into a caller-owned tight RGBA8 premultiplied buffer.
///
/// The buffer must contain exactly `scene.width * scene.height * 4` bytes. The format is
/// deliberately the same as `tiny_skia::Pixmap::data()` so native integrations can later
/// add their own stride and channel-order conversion without changing the core contract.
pub fn render_scene_into(scene: &Scene, frame: f32, output: &mut [u8]) -> Result<(), RenderError> {
    render_scene_into_with_media(scene, frame, output, &MediaMap::new())
}

/// Like [`render_scene_into`], with resolved image media available to the scene.
pub fn render_scene_into_with_media(
    scene: &Scene,
    frame: f32,
    output: &mut [u8],
    media: &MediaMap,
) -> Result<(), RenderError> {
    let expected = scene.width as usize * scene.height as usize * 4;
    if output.len() != expected {
        return Err(RenderError::OutputBufferSize { expected, actual: output.len() });
    }
    let pm = render_scene_with_media(scene, frame, media);
    output.copy_from_slice(pm.data());
    Ok(())
}

/// Render with resolved media available to `Node::Image` (uri lookups).
pub fn render_scene_with_media(scene: &Scene, frame: f32, media: &MediaMap) -> Pixmap {
    let mut pm = Pixmap::new(scene.width, scene.height).expect("nonzero scene dimensions");
    pm.fill(draw::hex(&scene.bg));
    draw_node(&scene.root, Transform::identity(), frame, scene.fps, &mut pm, None, 1.0, media);
    pm
}

fn compose(parent: Transform, x: &Option<Xform>, frame: f32, fps: f32) -> Transform {
    match x {
        None => parent,
        Some(x) => {
            let e = |v| expr::eval(v, frame, fps);
            let local = Transform::from_translate(e(&x.tx), e(&x.ty))
                .pre_rotate(e(&x.rot))
                .pre_scale(e(&x.sx), e(&x.sy));
            parent.pre_concat(local)
        }
    }
}

fn draw_node(
    n: &Node,
    parent: Transform,
    frame: f32,
    fps: f32,
    pm: &mut Pixmap,
    clip: Option<&Mask>,
    inherited_alpha: f32,
    media: &MediaMap,
) {
    let ev = |v| expr::eval(v, frame, fps);
    match n {
        Node::Group { transform, opacity, clip: gclip, blend, isolate, effects, children, .. } => {
            let t = compose(parent, transform, frame, fps);
            // Build this group's own clip mask, if any (single-level: a nested group's clip
            // REPLACES its ancestor's rather than intersecting with it — matches render-poc).
            let own = gclip.as_ref().and_then(|segs| draw::build_mask(pm.width(), pm.height(), segs, t, frame, fps));
            let eff = own.as_ref().or(clip); // prefer the group's own clip if present
            let op = ev(opacity) * inherited_alpha; // fold the incoming inherited alpha

            if *isolate || !effects.is_empty() {
                // Isolated / effect'd group: render children into their OWN fresh offscreen
                // buffer (not the shared `pm` — this is what keeps effects from leaking onto
                // siblings), run each effect kernel on that buffer, then composite the result
                // back onto the parent with the group's blend mode + this group's own opacity
                // (not multiplied further by `inherited_alpha` here — `inherited_alpha` was
                // already folded into `op`, and `op` is what we hand to `PixmapPaint.opacity`
                // below, mirroring the existing opacity-offscreen branch).
                let mut layer = Pixmap::new(pm.width(), pm.height()).unwrap();
                for c in children {
                    draw_node(c, t, frame, fps, &mut layer, eff, 1.0, media);
                }
                apply_effects(&mut layer, effects, frame, fps);
                pm.draw_pixmap(
                    0,
                    0,
                    layer.as_ref(),
                    &PixmapPaint { opacity: op, blend_mode: blend_mode(blend), ..Default::default() },
                    Transform::identity(),
                    None,
                );
            } else if children.len() == 1 {
                // Single child: fold the group's opacity into it directly — no offscreen layer.
                // Exact regardless of opacity, because the single child IS the whole subtree
                // (no sibling to double-composite against).
                draw_node(&children[0], t, frame, fps, pm, eff, op, media);
            } else if op < 0.999 {
                // Multiple children under <1 opacity: siblings may overlap, so they must be
                // composited as a unit via an offscreen layer to avoid double-darkening overlaps.
                let mut layer = Pixmap::new(pm.width(), pm.height()).unwrap();
                for c in children {
                    draw_node(c, t, frame, fps, &mut layer, eff, 1.0, media);
                }
                pm.draw_pixmap(
                    0,
                    0,
                    layer.as_ref(),
                    &PixmapPaint { opacity: op, ..Default::default() },
                    Transform::identity(),
                    None,
                );
            } else {
                // op ~1: draw children directly, passing the (near-1) inherited alpha through.
                for c in children {
                    draw_node(c, t, frame, fps, pm, eff, op, media);
                }
            }
        }
        Node::Path { segs, fill, stroke, opacity, transform } => {
            let t = compose(parent, transform, frame, fps);
            if let Some(path) = draw::build_path(segs, frame, fps) {
                draw::paint_path(pm, &path, fill, stroke, t, ev(opacity) * inherited_alpha, frame, fps, clip);
            }
        }
        Node::Rect { x, y, w, h, r, fill, stroke, opacity, transform } => {
            let t = compose(parent, transform, frame, fps);
            let rr = r.as_ref().map(&ev).unwrap_or(0.0);
            if let Some(path) = draw::rrect_path(ev(x), ev(y), ev(w), ev(h), rr) {
                draw::paint_path(pm, &path, fill, stroke, t, ev(opacity) * inherited_alpha, frame, fps, clip);
            }
        }
        Node::Circle { cx, cy, rad, fill, stroke, opacity, transform } => {
            let t = compose(parent, transform, frame, fps);
            if let Some(path) = draw::circle_path(ev(cx), ev(cy), ev(rad)) {
                draw::paint_path(pm, &path, fill, stroke, t, ev(opacity) * inherited_alpha, frame, fps, clip);
            }
        }
        Node::Ellipse { cx, cy, rx, ry, fill, stroke, opacity, transform } => {
            let t = compose(parent, transform, frame, fps);
            if let Some(path) = draw::ellipse_path(ev(cx), ev(cy), ev(rx), ev(ry)) {
                draw::paint_path(pm, &path, fill, stroke, t, ev(opacity) * inherited_alpha, frame, fps, clip);
            }
        }
        Node::Image { x, y, w, h, uri, fit, opacity, transform } => {
            if let Some(img) = media.get(uri) {
                let t = compose(parent, transform, frame, fps);
                draw::draw_image(pm, img, ev(x), ev(y), ev(w), ev(h), fit, t, ev(opacity) * inherited_alpha, clip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::scene::Scene;

    #[test]
    fn render_into_matches_pixmap_data() {
        let j = r##"{"fps":30,"width":8,"height":8,"bg":"#000000",
          "root":{"type":"rect","x":2,"y":2,"w":4,"h":4,
            "fill":{"paint":"solid","color":"#30B4FC"}}}"##;
        let scene: Scene = serde_json::from_str(j).unwrap();
        let expected = render_scene(&scene, 0.0);
        let mut output = vec![0u8; 8 * 8 * 4];

        render_scene_into(&scene, 0.0, &mut output).unwrap();

        assert_eq!(output, expected.data());
    }

    #[test]
    fn render_into_rejects_wrong_output_buffer_size() {
        let j = r##"{"fps":30,"width":8,"height":8,"bg":"#000000",
          "root":{"type":"group","children":[]}}"##;
        let scene: Scene = serde_json::from_str(j).unwrap();

        let err = render_scene_into(&scene, 0.0, &mut [0u8; 4]).unwrap_err();

        assert_eq!(
            err,
            RenderError::OutputBufferSize { expected: 8 * 8 * 4, actual: 4 }
        );
    }

    #[test]
    fn group_rect_solid_fill_paints_center_pixel() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","transform":{"tx":8,"ty":8},
            "children":[{"type":"rect","x":0,"y":0,"w":48,"h":48,"fill":{"paint":"solid","color":"#30B4FC"}}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let px = pm.pixel(32, 32).unwrap();
        // #30B4FC = (48,180,252)
        assert!((px.red() as i16 - 48).abs() <= 2, "R off: {:?}", px);
        assert!((px.green() as i16 - 180).abs() <= 2, "G off: {:?}", px);
        assert!((px.blue() as i16 - 252).abs() <= 2, "B off: {:?}", px);
    }

    #[test]
    fn path_triangle_produces_non_bg_pixels() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"path","segs":[
            {"c":"move","x":32,"y":8},{"c":"line","x":56,"y":56},{"c":"line","x":8,"y":56},{"c":"close"}],
            "fill":{"paint":"solid","color":"#FFFFFF"}}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let mut non_bg = 0;
        for y in 0..64 {
            for x in 0..64 {
                if pm.pixel(x, y).unwrap().red() > 200 {
                    non_bg += 1;
                }
            }
        }
        assert!(non_bg > 0, "expected some white pixels from the filled triangle");
    }

    #[test]
    fn rotation_moves_a_corner() {
        let j = r##"{"fps":30,"width":256,"height":256,"bg":"#000000",
          "root":{"type":"group","transform":{"tx":128,"ty":128,"rot":90},
            "children":[{"type":"rect","x":0,"y":0,"w":80,"h":80,"fill":{"paint":"solid","color":"#FFFFFF"}}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let hit = pm.pixel(96, 150).unwrap();
        let miss = pm.pixel(168, 168).unwrap();
        assert!(hit.red() > 200, "rotated rect should cover (96,150), got {:?}", hit);
        assert!(miss.red() < 50, "unrotated position should be bg, got {:?}", miss);
    }

    #[test]
    fn group_opacity_halves_coverage() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","opacity":0.5,
            "children":[{"type":"rect","x":8,"y":8,"w":48,"h":48,"fill":{"paint":"solid","color":"#FFFFFF"}}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let px = pm.pixel(32, 32).unwrap();
        assert!(px.red() > 100 && px.red() < 160, "expected ~50% grey, got {:?}", px);
    }

    #[test]
    fn multichild_overlap_not_double_darkened() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","opacity":0.5,
            "children":[
              {"type":"rect","x":8,"y":8,"w":40,"h":40,"fill":{"paint":"solid","color":"#FFFFFF"}},
              {"type":"rect","x":16,"y":16,"w":40,"h":40,"fill":{"paint":"solid","color":"#FFFFFF"}}
            ]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let px = pm.pixel(24, 24).unwrap();
        assert!(px.red() > 100 && px.red() < 160, "expected ~50% grey in overlap, got {:?}", px);
    }

    #[test]
    fn nested_single_child_alpha_multiplies() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","opacity":0.5,
            "children":[{"type":"group","opacity":0.5,
              "children":[{"type":"rect","x":8,"y":8,"w":48,"h":48,"fill":{"paint":"solid","color":"#FFFFFF"}}]}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let px = pm.pixel(32, 32).unwrap();
        assert!(px.red() > 40 && px.red() < 90, "expected ~25% grey, got {:?}", px);
    }

    #[test]
    fn group_clip_masks_children() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group",
            "clip":[{"c":"move","x":32,"y":12},
                    {"c":"cubic","c1x":43,"c1y":12,"c2x":52,"c2y":21,"x":52,"y":32},
                    {"c":"cubic","c1x":52,"c1y":43,"c2x":43,"c2y":52,"x":32,"y":52},
                    {"c":"cubic","c1x":21,"c1y":52,"c2x":12,"c2y":43,"x":12,"y":32},
                    {"c":"cubic","c1x":12,"c1y":21,"c2x":21,"c2y":12,"x":32,"y":12},
                    {"c":"close"}],
            "children":[{"type":"rect","x":0,"y":0,"w":64,"h":64,"fill":{"paint":"solid","color":"#FFFFFF"}}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        assert!(pm.pixel(32, 32).unwrap().red() > 200, "center should be inside clip (white)");
        assert!(pm.pixel(3, 3).unwrap().red() < 40, "corner should be clipped out (bg)");
    }

    #[test]
    fn determinism_same_frame_twice_is_byte_identical() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#123456",
          "root":{"type":"group","transform":{"tx":8,"ty":8},
            "children":[{"type":"circle","cx":24,"cy":24,"rad":20,"fill":{"paint":"solid","color":"#ABCDEF"}}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let a = render_scene(&s, 0.0);
        let b = render_scene(&s, 0.0);
        assert_eq!(a.data(), b.data());
    }

    #[test]
    fn isolated_blur_effect_softens_rect_edges() {
        let scene = |isolated: bool| {
            let group = if isolated {
                r##"{"type":"group","isolate":true,"effects":[{"kind":"blur","params":{"radius":6}}],
                  "children":[{"type":"rect","x":16,"y":16,"w":32,"h":32,"fill":{"paint":"solid","color":"#FFFFFF"}}]}"##
                    .to_string()
            } else {
                r##"{"type":"group",
                  "children":[{"type":"rect","x":16,"y":16,"w":32,"h":32,"fill":{"paint":"solid","color":"#FFFFFF"}}]}"##
                    .to_string()
            };
            format!(r##"{{"fps":30,"width":64,"height":64,"bg":"#000000","root":{group}}}"##)
        };
        let sharp: Scene = serde_json::from_str(&scene(false)).unwrap();
        let blurred: Scene = serde_json::from_str(&scene(true)).unwrap();
        let pm_sharp = render_scene(&sharp, 0.0);
        let pm_blurred = render_scene(&blurred, 0.0);
        // Just outside the rect's sharp edge (x=15, the crisp version is pure background),
        // the blurred version should have bled some brightness across the edge.
        let sharp_edge = pm_sharp.pixel(15, 32).unwrap().red();
        let blurred_edge = pm_blurred.pixel(15, 32).unwrap().red();
        assert_ne!(sharp_edge, blurred_edge, "blur should change edge pixel bytes vs the sharp rect");
        assert!(blurred_edge > sharp_edge, "blurred edge should be brighter than the sharp bg pixel");
    }

    #[test]
    fn blend_add_is_brighter_than_normal_over_background() {
        let scene = |blend: &str| {
            format!(
                r##"{{"fps":30,"width":64,"height":64,"bg":"#000000",
              "root":{{"type":"group","children":[
                {{"type":"rect","x":0,"y":0,"w":64,"h":64,"fill":{{"paint":"solid","color":"#404040"}}}},
                {{"type":"group","isolate":true,"blend":"{blend}",
                  "effects":[{{"kind":"blur","params":{{"radius":1}}}}],
                  "children":[{{"type":"rect","x":0,"y":0,"w":64,"h":64,"fill":{{"paint":"solid","color":"#404040"}}}}]}}
              ]}}}}"##
            )
        };
        let normal: Scene = serde_json::from_str(&scene("normal")).unwrap();
        let add: Scene = serde_json::from_str(&scene("add")).unwrap();
        let pm_normal = render_scene(&normal, 0.0);
        let pm_add = render_scene(&add, 0.0);
        let v_normal = pm_normal.pixel(32, 32).unwrap().red();
        let v_add = pm_add.pixel(32, 32).unwrap().red();
        assert!(v_add > v_normal, "add blend should be brighter than normal: add={v_add} normal={v_normal}");
    }

    #[test]
    fn effects_on_one_sibling_do_not_leak_to_the_other() {
        let with_sibling = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","children":[
            {"type":"group","isolate":true,"effects":[{"kind":"blur","params":{"radius":8}}],
              "children":[{"type":"rect","x":0,"y":0,"w":32,"h":32,"fill":{"paint":"solid","color":"#FFFFFF"}}]},
            {"type":"rect","x":32,"y":32,"w":32,"h":32,"fill":{"paint":"solid","color":"#30B4FC"}}
          ]}}"##;
        let alone = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","children":[
            {"type":"rect","x":32,"y":32,"w":32,"h":32,"fill":{"paint":"solid","color":"#30B4FC"}}
          ]}}"##;
        let s1: Scene = serde_json::from_str(with_sibling).unwrap();
        let s2: Scene = serde_json::from_str(alone).unwrap();
        let pm1 = render_scene(&s1, 0.0);
        let pm2 = render_scene(&s2, 0.0);
        // Sample well inside the plain sibling's rect (32..64, 32..64), away from any
        // possible blur bleed from the other group (which occupies 0..32, 0..32).
        for (x, y) in [(48u32, 48u32), (40, 56), (60, 60)] {
            assert_eq!(
                pm1.pixel(x, y).unwrap(),
                pm2.pixel(x, y).unwrap(),
                "plain sibling's own pixels must be unaffected by the other sibling's effects at ({x},{y})"
            );
        }
    }

    #[test]
    fn effected_scene_renders_deterministically() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","isolate":true,
            "effects":[{"kind":"glitch","params":{"intensity":0.5,"seed":7}},{"kind":"blur","params":{"radius":2}}],
            "children":[{"type":"rect","x":8,"y":8,"w":48,"h":48,"fill":{"paint":"solid","color":"#FFFFFF"}}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let a = render_scene(&s, 3.0);
        let b = render_scene(&s, 3.0);
        assert_eq!(a.data(), b.data(), "effected render must be byte-identical across runs");
    }

    #[test]
    fn plain_group_without_isolate_or_effects_is_unchanged() {
        // Regression guard: a Group with neither isolate nor effects must render exactly
        // like before this feature existed (no offscreen detour introduced).
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#000000",
          "root":{"type":"group","opacity":0.5,
            "children":[
              {"type":"rect","x":8,"y":8,"w":40,"h":40,"fill":{"paint":"solid","color":"#FFFFFF"}},
              {"type":"rect","x":16,"y":16,"w":40,"h":40,"fill":{"paint":"solid","color":"#FFFFFF"}}
            ]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        let pm = render_scene(&s, 0.0);
        let px = pm.pixel(24, 24).unwrap();
        assert!(px.red() > 100 && px.red() < 160, "expected ~50% grey in overlap, got {:?}", px);
    }

    #[test]
    fn image_node_draws_from_the_media_map() {
        // a 2x2 solid-red source pixmap, referenced by uri "card"
        let mut src = Pixmap::new(2, 2).unwrap();
        src.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let mut media = MediaMap::new();
        media.insert("card".to_string(), src);

        let scene: Scene = serde_json::from_value(serde_json::json!({
            "fps": 30, "width": 40, "height": 40, "bg": "#000000",
            "root": { "type": "image", "x": 0, "y": 0, "w": 40, "h": 40, "uri": "card", "fit": "fill" }
        })).unwrap();

        let pm = render_scene_with_media(&scene, 0.0, &media);
        let px = pm.pixel(20, 20).unwrap();
        assert!(px.red() > 200 && px.green() < 40, "expected the red card, got {px:?}");

        // without the media map, the Image is a no-op (bg stays black) — no panic
        let empty = render_scene(&scene, 0.0);
        assert_eq!(empty.pixel(20, 20).unwrap().red(), 0, "no media → nothing drawn");
    }
}
