//! End-to-end: `CompNode::Block(TextBlock)` -> `lower::lower` -> `ir::scene::Scene` ->
//! `renderer::render_scene`. Proves the whole Composition -> lower -> render pipeline
//! produces actual glyph ink, not just that each stage's unit tests pass in isolation.

use ir::comp::{CompNode, TextBlock, TextBlockType, TextRun};
use lower::FontSet;
use typography::font::Font;

fn test_font() -> Font {
    // WASM-safe: `include_bytes!` bundles the font at compile time, no fs access at runtime.
    Font::load(include_bytes!("../../typography/assets/BeVietnamPro-Regular.ttf")).expect("load VN font")
}

fn font_set() -> FontSet {
    let mut m = FontSet::new();
    m.insert("default".to_string(), test_font());
    m
}

#[test]
fn composition_to_lower_to_render_produces_glyph_ink() {
    let tb = TextBlock {
        _t: TextBlockType::TextBlock,
        justify: false,
        block_width: 900.0,
        runs: vec![TextRun {
            text: "Tôi".to_string(),
            size_class: "big".to_string(),
            fill: Some("#000000".to_string()),
            anims: vec![],
            t_in: 0.0,
        }],
        camera: None,
    };
    let comp = CompNode::Block(Box::new(tb));
    let fonts = font_set();

    let (frame_w, frame_h, fps) = (1080.0, 1920.0, 30.0);
    let scene_node = lower::lower(&comp, &fonts, fps, frame_w, frame_h);

    let scene = ir::scene::Scene {
        version: 1,
        fps,
        width: frame_w as u32,
        height: frame_h as u32,
        bg: "#FFFFFF".to_string(),
        root: scene_node,
        audio: vec![],
        visual: vec![],
    };

    let pm = renderer::render_scene(&scene, 0.0);

    let mut dark = 0;
    for y in 0..pm.height() {
        for x in 0..pm.width() {
            if pm.pixel(x, y).unwrap().red() < 80 {
                dark += 1;
            }
        }
    }
    assert!(dark > 100, "expected dark glyph pixels for \"Tôi\" rendered end-to-end, got {dark}");
}

#[test]
fn animated_textblock_renders_motion_and_settles_with_ink() {
    use ir::comp::{Anim, AnimTarget};

    let tb = TextBlock {
        _t: TextBlockType::TextBlock,
        justify: false,
        block_width: 900.0,
        runs: vec![TextRun {
            text: "Tôi".to_string(),
            size_class: "big".to_string(),
            fill: Some("#000000".to_string()),
            anims: vec![Anim {
                target: AnimTarget::Word,
                preset: "fadeUp".to_string(),
                origin: "baseline".to_string(),
                stagger: None,
            }],
            t_in: 0.0,
        }],
        camera: None,
    };
    let comp = CompNode::Block(Box::new(tb));
    let fonts = font_set();
    let (frame_w, frame_h, fps) = (1080.0, 1920.0, 30.0);
    let scene_node = lower::lower(&comp, &fonts, fps, frame_w, frame_h);
    let scene = ir::scene::Scene {
        version: 1,
        fps,
        width: frame_w as u32,
        height: frame_h as u32,
        bg: "#FFFFFF".to_string(),
        root: scene_node,
        audio: vec![],
        visual: vec![],
    };

    // frame 0: entrance just starting (near-transparent, offset down).
    let early = renderer::render_scene(&scene, 0.0);
    // frame 60 (2s @ 30fps): well past the 0.42s entrance window -> settled in place, opaque.
    let settled = renderer::render_scene(&scene, 60.0);

    assert_ne!(early.data(), settled.data(), "entrance animation should change pixels between frame 0 and the settled frame");

    let mut dark = 0;
    for y in 0..settled.height() {
        for x in 0..settled.width() {
            if settled.pixel(x, y).unwrap().red() < 80 {
                dark += 1;
            }
        }
    }
    assert!(dark > 100, "expected dark glyph pixels once settled, got {dark}");
}

#[test]
fn determinism_frame_zero_rendered_twice_is_byte_identical() {
    let tb = TextBlock {
        _t: TextBlockType::TextBlock,
        justify: false,
        block_width: 900.0,
        runs: vec![TextRun {
            text: "Tôi".to_string(),
            size_class: "big".to_string(),
            fill: Some("#000000".to_string()),
            anims: vec![],
            t_in: 0.0,
        }],
        camera: None,
    };
    let comp = CompNode::Block(Box::new(tb));
    let fonts = font_set();
    let (frame_w, frame_h, fps) = (1080.0, 1920.0, 30.0);
    let scene_node = lower::lower(&comp, &fonts, fps, frame_w, frame_h);
    let scene = ir::scene::Scene {
        version: 1,
        fps,
        width: frame_w as u32,
        height: frame_h as u32,
        bg: "#FFFFFF".to_string(),
        root: scene_node,
        audio: vec![],
        visual: vec![],
    };

    let a = renderer::render_scene(&scene, 0.0);
    let b = renderer::render_scene(&scene, 0.0);
    assert_eq!(a.data(), b.data());
}

#[test]
fn glow_effect_on_kinetic_text_halos_the_background_around_glyphs() {
    use ir::scene::Effect;
    use std::collections::BTreeMap;

    // Same "Tôi" fixture as the other e2e tests, but on a dark background with white
    // fill: glow's threshold+blur+additive-composite path needs a *bright* foreground
    // (glow keeps pixels with luma >= threshold, then blurs+adds them back) to bloom
    // visibly outward against a dark bg — the black-on-white setup used above has this
    // inverted, so this test uses a dedicated white-on-black variant.
    let tb = TextBlock {
        _t: TextBlockType::TextBlock,
        justify: false,
        block_width: 900.0,
        runs: vec![TextRun {
            text: "Tôi".to_string(),
            size_class: "big".to_string(),
            fill: Some("#FFFFFF".to_string()),
            anims: vec![],
            t_in: 0.0,
        }],
        camera: None,
    };
    let comp = CompNode::Block(Box::new(tb));
    let fonts = font_set();
    let (frame_w, frame_h, fps) = (1080.0, 1920.0, 30.0);
    let scene_node = lower::lower(&comp, &fonts, fps, frame_w, frame_h);

    let plain_scene = ir::scene::Scene {
        version: 1,
        fps,
        width: frame_w as u32,
        height: frame_h as u32,
        bg: "#000000".to_string(),
        root: scene_node.clone(),
        audio: vec![],
        visual: vec![],
    };
    let plain = renderer::render_scene(&plain_scene, 0.0);

    // Wrap the same lowered text-block node in an isolated glow-effect group.
    let mut params = BTreeMap::new();
    params.insert("radius".to_string(), expr::Val::Num(14.0));
    params.insert("intensity".to_string(), expr::Val::Num(2.5));
    params.insert("threshold".to_string(), expr::Val::Num(0.3));
    let glow_group = ir::scene::Node::Group {
        transform: None,
        opacity: expr::v1(),
        clip: None,
        blend: None,
        isolate: true,
        effects: vec![Effect { kind: "glow".to_string(), params }],
        children: vec![scene_node],
        id: None,
    };
    let glow_scene =
        ir::scene::Scene {
            version: 1,
            fps,
            width: frame_w as u32,
            height: frame_h as u32,
            bg: "#000000".to_string(),
            root: glow_group,
            audio: vec![],
            visual: vec![],
        };
    let glowed = renderer::render_scene(&glow_scene, 0.0);

    // Find a background pixel just outside the glyph ink in the plain render (fully
    // black bg) and confirm the same pixel picks up a green-ish glow halo once the
    // glow effect is applied — proving the halo is real, not just glyph ink itself.
    let mut found_halo = false;
    'search: for y in (0..plain.height()).step_by(2) {
        for x in (0..plain.width()).step_by(2) {
            let bg_px = plain.pixel(x, y).unwrap();
            // "background" in the plain render: fully dark (no glyph ink here).
            if bg_px.red() < 10 && bg_px.green() < 10 && bg_px.blue() < 10 {
                let glow_px = glowed.pixel(x, y).unwrap();
                if glow_px.green() > 20 || glow_px.red() > 20 || glow_px.blue() > 20 {
                    found_halo = true;
                    break 'search;
                }
            }
        }
    }
    assert!(found_halo, "expected at least one background pixel near the glyphs to pick up a non-zero glow halo");
}
