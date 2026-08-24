//! `TextBlock` -> shaped/outlined/laid-out glyph `Path`s inside a camera `Group`.
//!
//! Two-pass line layout (ports `layout()`/`camera_for()` from
//! `projects/mintube/poc/kinetic-text-poc/kinetic_text.py`):
//!  1. shape each run at its `sizeClass` px to get natural widths -> greedy-wrap into lines.
//!  2. per line: `justify_scale` to `blockWidth`, re-shape+outline at the justified size,
//!     align every run in the line to one shared baseline (the kinetic-text-poc fix — a
//!     naive per-run baseline drifts when runs mix sizeClasses on one line).
//!
//! Emits: camera `Group` (fit_bbox of the whole block) -> [block-anim `Group`] ->
//! per-run `Group` (placed at the run's baseline origin) -> [word-anim `Group`] ->
//! glyph `Path` nodes, or — if the run has a `char`-target `Anim` — per-glyph `Group`s
//! (each carrying its own composed entrance transform) in place of the flat glyph list.
//! `Anim` explosion (`crate::anim`) always happens at the FINEST granularity any of a
//! run's anims target; coarser (`word`/`line`/`block`) anims wrap the finer content in
//! an outer `Group` rather than replacing it.

use crate::anim::{self, ENTRANCE_DUR_SEC};
use crate::map::{color_fill, contour_to_segs, size_class_px};
use crate::FontSet;
use expr::{v0, v1, Val};
use ir::comp::{Anim, AnimTarget, TextBlock};
use ir::scene::{Fill, Node, Xform};
use typography::font::{Font, PlacedGlyph};
use typography::layout::{fit_bbox, justify_scale};
use typography::outline::{outline_run, Contour, PathSeg};

const SPACE_FRAC: f32 = 0.30;
const LINE_GAP: f32 = 0.16;
const JUSTIFY_MIN: f32 = 0.72;
const JUSTIFY_MAX: f32 = 1.70;

fn pick_font(fonts: &FontSet) -> &Font {
    fonts
        .get("default")
        .or_else(|| fonts.values().next())
        .expect(r#"lower: FontSet must contain at least one font (e.g. keyed "default")"#)
}

/// A run assigned to a line during the greedy-wrap pass.
struct LineEntry {
    run_idx: usize,
    base_px: f32,
}

/// A run after the justified re-shape, ready to place.
struct Placed {
    origin_x: f32,
    contours: Vec<Contour>,
    glyphs: Vec<PlacedGlyph>,
    px: f32,
    ascent: f32,
    descent: f32,
}

/// anims on `run` that target `target`, in declaration order.
fn anims_for(run_anims: &[Anim], target: AnimTarget) -> Vec<&Anim> {
    run_anims.iter().filter(|a| std::mem::discriminant(&a.target) == std::mem::discriminant(&target)).collect()
}

/// Build the composed (transform, opacity) for a set of same-target anims applied to one
/// element at stagger `index`, then pivot it about that element's resolved origin anchor.
///
/// `pivy` is the *baseline-relative* typographic-line pivot (`anim::origin_pivot_y`) — correct
/// for word/char targets, whose local space is baseline-at-0 (mirrors the run `Group`'s
/// `ty = bl`). It is NOT valid for the block target: see `composed_entrance_block`.
fn composed_entrance(anims: &[&Anim], index: usize, t_in: f32, dur: f32, font: &Font, px: f32, pivx: f32) -> (Xform, Val) {
    let (xform, opacity) = composed_entrance_xform(anims, index, t_in, dur, px);
    // all anims on one element share one origin resolution (first anim's origin; matches
    // the common case of a single anim per target — composing anims with *different*
    // origins on the same element is a follow-up).
    let pivy = anims.first().map(|a| anim::origin_pivot_y(font, &a.origin, px)).unwrap_or(0.0);
    (anim::apply_origin(xform, pivx, pivy), opacity)
}

/// Block-target variant of `composed_entrance`: the block `Group` wraps `run_groups` whose
/// own transforms already carry `ty = bl` (block-space baseline y), so the block's pivot must
/// live in BLOCK space too — the block's ink-bbox vertical center, NOT the baseline-relative
/// `anim::origin_pivot_y` (which is 0 for "baseline" and would pivot about the block's top
/// edge instead of its center for a SCALE preset like `zoomIn`/`backInUp`).
fn composed_entrance_block(anims: &[&Anim], t_in: f32, dur: f32, px: f32, pivx: f32, pivy: f32) -> (Xform, Val) {
    let (xform, opacity) = composed_entrance_xform(anims, 0, t_in, dur, px);
    (anim::apply_origin(xform, pivx, pivy), opacity)
}

/// Shared preset-compose step for `composed_entrance`/`composed_entrance_block` (everything
/// except the pivot resolution, which differs by target space).
fn composed_entrance_xform(anims: &[&Anim], index: usize, t_in: f32, dur: f32, px: f32) -> (Xform, Val) {
    let per_anim: Vec<(Xform, Val)> = anims
        .iter()
        .map(|a| {
            let offset = t_in + index as f32 * a.stagger.unwrap_or(0.0);
            anim::preset(&a.preset)(offset, dur, px)
        })
        .collect();
    anim::compose(per_anim)
}

pub fn lower_text_block(tb: &TextBlock, fonts: &FontSet, fps: f32, frame_w: f32, frame_h: f32) -> Node {
    let font = pick_font(fonts);
    let entrance_dur = ENTRANCE_DUR_SEC * fps;

    // `line`-target anims are schema-accepted but not yet implemented (no per-line wrap
    // exists — only `block`/`word`/`char` do). Rather than silently dropping them, make the
    // no-op visible so a Composition author isn't surprised their anim never rendered.
    // TODO: line-target wrapping (wrap each line's run Groups in its own anim Group, mirroring
    // the block-target wrap below but per-line instead of once for the whole block).
    if tb.runs.iter().any(|r| !anims_for(&r.anims, AnimTarget::Line).is_empty()) {
        eprintln!("lower: warning: TextBlock has a `line`-target Anim — line-target anims are not yet implemented and will be dropped (no-op). Use `word` or `block` instead, or track TODO: line-target wrapping.");
    }

    // --- pass 1: natural sizing (at each run's own sizeClass px) + greedy wrap ----------
    let base_px: Vec<f32> = tb.runs.iter().map(|r| size_class_px(&r.size_class)).collect();
    let natural_w: Vec<f32> = tb
        .runs
        .iter()
        .zip(&base_px)
        .map(|(r, &px)| font.shape(&r.text, px).iter().map(|g| g.advance).sum())
        .collect();

    let mut lines: Vec<Vec<LineEntry>> = Vec::new();
    let mut cur: Vec<LineEntry> = Vec::new();
    let mut cur_w = 0.0f32;
    for idx in 0..tb.runs.len() {
        let px = base_px[idx];
        let w = natural_w[idx];
        let sp = if cur.is_empty() { 0.0 } else { px * SPACE_FRAC };
        if !cur.is_empty() && cur_w + sp + w > tb.block_width {
            lines.push(std::mem::take(&mut cur));
            cur_w = w;
            cur.push(LineEntry { run_idx: idx, base_px: px });
        } else {
            cur_w += sp + w;
            cur.push(LineEntry { run_idx: idx, base_px: px });
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }

    // --- pass 2: per-line justify, shared baseline, placement ---------------------------
    let mut run_groups: Vec<Node> = Vec::with_capacity(tb.runs.len());
    let mut y = 0.0f32;
    let (mut bminx, mut bminy, mut bmaxx, mut bmaxy) =
        (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);

    for line in &lines {
        // natural width of the line, mirroring the wrap accumulation above.
        let nat: f32 = line
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let sp = if i == 0 { 0.0 } else { e.base_px * SPACE_FRAC };
                sp + natural_w[e.run_idx]
            })
            .sum();
        let sc = if tb.justify && nat > 0.0 {
            justify_scale(nat, tb.block_width, JUSTIFY_MIN, JUSTIFY_MAX)
        } else {
            1.0
        };

        let mut placed: Vec<Placed> = Vec::with_capacity(line.len());
        let mut x = 0.0f32;
        for (i, e) in line.iter().enumerate() {
            let final_px = e.base_px * sc;
            if i > 0 {
                x += final_px * SPACE_FRAC;
            }
            let text = &tb.runs[e.run_idx].text;
            let glyphs = font.shape(text, final_px);
            let w: f32 = glyphs.iter().map(|g| g.advance).sum();
            let contours = outline_run(font, &glyphs, final_px);
            let m = font.metrics(final_px);
            placed.push(Placed {
                origin_x: x,
                contours,
                glyphs,
                px: final_px,
                ascent: m.ascent,
                descent: m.descent,
            });
            x += w;
        }

        // shared line baseline (the kinetic-text-poc fix): the tallest run in the line
        // sets the line's ascent/descent, and every run — regardless of its own size —
        // is placed on the resulting single baseline `bl`.
        let line_ascent = placed.iter().fold(0.0f32, |a, p| a.max(p.ascent));
        let line_descent = placed.iter().fold(0.0f32, |a, p| a.max(p.descent));
        let bl = y + line_ascent;

        for (e, p) in line.iter().zip(placed.iter()) {
            let run = &tb.runs[e.run_idx];
            let fill: Option<Fill> = run.fill.as_deref().map(color_fill);

            let char_anims = anims_for(&run.anims, AnimTarget::Char);
            let word_anims = anims_for(&run.anims, AnimTarget::Word);

            // --- finest content: either flat glyph Paths, or (if any char-target anim)
            // one Group per glyph, each carrying its own composed entrance transform. ---
            let content: Vec<Node> = if !char_anims.is_empty() {
                p.glyphs
                    .iter()
                    .enumerate()
                    .map(|(gi, g)| {
                        let glyph_contours = outline_run(font, std::slice::from_ref(g), p.px);
                        // ONE Path per glyph: all contours as subpaths so nonzero-winding
                        // carves counters (the hole in o/ô/a/e/p). Separate Paths would fill
                        // each contour solid, filling the counter.
                        let glyph_paths: Vec<Node> = vec![Node::Path {
                            segs: glyph_contours.iter().flat_map(contour_to_segs).collect(),
                            fill: fill.clone(),
                            stroke: None,
                            opacity: v1(),
                            transform: None,
                        }];
                        let pivx = contour_bbox(&glyph_contours).map(|(mnx, _, mxx, _)| (mnx + mxx) / 2.0).unwrap_or(g.x);
                        let (xform, opacity) =
                            composed_entrance(&char_anims, gi, run.t_in, entrance_dur, font, p.px, pivx);
                        Node::Group {
                            transform: Some(xform),
                            opacity,
                            clip: None,
                            blend: None,
                            isolate: false,
                            effects: vec![],
                            children: glyph_paths,
                            id: None,
                        }
                    })
                    .collect()
            } else {
                // ONE Path per run: all glyphs' contours as subpaths, one fill. Nonzero-winding
                // carves each glyph's counter; non-overlapping glyphs coexist safely in one path.
                vec![Node::Path {
                    segs: p.contours.iter().flat_map(contour_to_segs).collect(),
                    fill: fill.clone(),
                    stroke: None,
                    opacity: v1(),
                    transform: None,
                }]
            };

            // --- wrap in a word-anim Group if this run has a word-target anim ----------
            let content = if !word_anims.is_empty() {
                let pivx = contour_bbox(&p.contours).map(|(mnx, _, mxx, _)| (mnx + mxx) / 2.0).unwrap_or(0.0);
                let (xform, opacity) =
                    composed_entrance(&word_anims, e.run_idx, run.t_in, entrance_dur, font, p.px, pivx);
                vec![Node::Group {
                    transform: Some(xform),
                    opacity,
                    clip: None,
                    blend: None,
                    isolate: false,
                    effects: vec![],
                    children: content,
                    id: None,
                }]
            } else {
                content
            };

            if let Some((minx, miny, maxx, maxy)) = contour_bbox(&p.contours) {
                bminx = bminx.min(p.origin_x + minx);
                bminy = bminy.min(bl + miny);
                bmaxx = bmaxx.max(p.origin_x + maxx);
                bmaxy = bmaxy.max(bl + maxy);
            }

            run_groups.push(Node::Group {
                transform: Some(Xform { tx: Val::Num(p.origin_x), ty: Val::Num(bl), rot: v0(), sx: v1(), sy: v1() }),
                opacity: v1(),
                clip: None,
                blend: None,
                isolate: false,
                effects: vec![],
                children: content,
                id: Some(format!("run:{}", e.run_idx)),
            });
        }

        y += (line_ascent + line_descent) * (1.0 + LINE_GAP);
    }

    // --- block-target anims: wrap the whole run-group list in one more Group -----------
    // (the finest-explosion rule only applies within a run; `block` is coarser than every
    // run, so it always wraps rather than explodes — there's only ever one block).
    let block_hit = tb.runs.iter().find_map(|r| {
        let block_anims = anims_for(&r.anims, AnimTarget::Block);
        if block_anims.is_empty() {
            None
        } else {
            Some((r.t_in, block_anims))
        }
    });
    let run_groups = if let Some((t_in, block_anims)) = block_hit {
        let bbox = if bminx.is_finite() { (bminx, bminy, bmaxx, bmaxy) } else { (0.0, 0.0, 1.0, 1.0) };
        let pivx = (bbox.0 + bbox.2) / 2.0;
        let pivy = (bbox.1 + bbox.3) / 2.0;
        let (xform, opacity) = composed_entrance_block(&block_anims, t_in, entrance_dur, base_px[0], pivx, pivy);
        vec![Node::Group {
            transform: Some(xform),
            opacity,
            clip: None,
            blend: None,
            isolate: false,
            effects: vec![],
            children: run_groups,
            id: None,
        }]
    } else {
        run_groups
    };

    // --- camera: fit the whole block's ink bbox into the frame --------------------------
    let bbox = if bminx.is_finite() { (bminx, bminy, bmaxx, bmaxy) } else { (0.0, 0.0, 1.0, 1.0) };
    // Default margin so the block never fills edge-to-edge (pad=0 clips outermost glyphs at
    // the frame boundary via AA/side-bearings). ~10% of the smaller frame dimension, matching
    // the kinetic-text-poc's PAD=110 at 1080. An explicit `camera.pad` overrides.
    let pad = tb
        .camera
        .as_ref()
        .map(|c| c.pad)
        .unwrap_or_else(|| 0.10 * frame_w.min(frame_h));
    // Caption placement (`max_w_frac` set): don't fill the frame — scale the block so its ink
    // width is `max_w_frac * frame_w` (capped at 1.0 so we never enlarge), centered horizontally
    // and anchored vertically. Otherwise fall back to fill-the-frame hero fit.
    let caption = tb.camera.as_ref().and_then(|c| c.max_w_frac.map(|f| (f, c.anchor.clone())));
    let cam_transform = if let Some((w_frac, anchor)) = caption {
        let (minx, miny, maxx, maxy) = bbox;
        let bw = (maxx - minx).max(1.0);
        let cx = (minx + maxx) / 2.0;
        let scale = ((w_frac * frame_w) / bw).min(1.0);
        let margin = pad;
        let ty = match anchor.as_str() {
            "top" => margin - scale * miny,
            "center" => frame_h / 2.0 - scale * ((miny + maxy) / 2.0),
            _ => (frame_h - margin) - scale * maxy, // "bottom"
        };
        Xform {
            tx: Val::Num(frame_w / 2.0 - scale * cx),
            ty: Val::Num(ty),
            rot: v0(),
            sx: Val::Num(scale),
            sy: Val::Num(scale),
        }
    } else {
        let cam = fit_bbox(bbox, frame_w, frame_h, pad);
        Xform {
            tx: Val::Num(frame_w / 2.0 - cam.scale * cam.cx),
            ty: Val::Num(frame_h / 2.0 - cam.scale * cam.cy),
            rot: v0(),
            sx: Val::Num(cam.scale),
            sy: Val::Num(cam.scale),
        }
    };

    Node::Group {
        transform: Some(cam_transform),
        opacity: v1(),
        clip: None,
        blend: None,
        isolate: false,
        effects: vec![],
        children: run_groups,
        id: Some("block".to_string()),
    }
}

/// Ink bbox (minx, miny, maxx, maxy) of a run's outlined contours, in the run's own local
/// space (baseline at y=0). Control points are included (a conservative but cheap bound).
fn contour_bbox(cs: &[Contour]) -> Option<(f32, f32, f32, f32)> {
    let mut acc: Option<(f32, f32, f32, f32)> = None;
    let upd = |acc: &mut Option<(f32, f32, f32, f32)>, x: f32, y: f32| {
        *acc = Some(match *acc {
            Some((mnx, mny, mxx, mxy)) => (mnx.min(x), mny.min(y), mxx.max(x), mxy.max(y)),
            None => (x, y, x, y),
        });
    };
    for c in cs {
        for s in &c.segs {
            match *s {
                PathSeg::Move { x, y } | PathSeg::Line { x, y } => upd(&mut acc, x, y),
                PathSeg::Quad { cx, cy, x, y } => {
                    upd(&mut acc, cx, cy);
                    upd(&mut acc, x, y);
                }
                PathSeg::Cubic { c1x, c1y, c2x, c2y, x, y } => {
                    upd(&mut acc, c1x, c1y);
                    upd(&mut acc, c2x, c2y);
                    upd(&mut acc, x, y);
                }
                PathSeg::Close => {}
            }
        }
    }
    acc
}

#[cfg(test)]
fn test_font() -> Font {
    Font::load(include_bytes!("../../typography/assets/BeVietnamPro-Regular.ttf")).expect("load VN font")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::comp::{AnimTarget, CompNode, TextBlockType, TextRun};
    use ir::scene::Seg;

    fn font_set() -> FontSet {
        let mut m = FontSet::new();
        m.insert("default".to_string(), test_font());
        m
    }

    fn run(text: &str, size_class: &str) -> TextRun {
        TextRun {
            text: text.to_string(),
            size_class: size_class.to_string(),
            fill: Some("#1AD67D".to_string()),
            anims: vec![],
            t_in: 0.0,
        }
    }

    fn block(runs: Vec<TextRun>, block_width: f32) -> TextBlock {
        TextBlock { _t: TextBlockType::TextBlock, justify: false, block_width, runs, camera: None }
    }

    #[test]
    fn one_run_textblock_lowers_to_camera_group_run_group_glyph_paths() {
        let tb = block(vec![run("Tôi", "big")], 900.0);
        let fonts = font_set();
        let out = lower_text_block(&tb, &fonts, 30.0, 1080.0, 1920.0);

        let (run_groups, cam_transform) = match &out {
            Node::Group { children, transform, .. } => (children, transform),
            _ => panic!("expected a camera Group"),
        };
        assert!(cam_transform.is_some(), "camera Group must carry a fit_bbox transform");
        assert_eq!(run_groups.len(), 1, "one run -> one run Group");

        // A run lowers to ONE Path (all glyph contours as subpaths, so nonzero-winding carves
        // counters). Count subpaths (= Move commands = contours).
        fn run_path_subpaths(camera_group: &Node) -> usize {
            let Node::Group { children, .. } = camera_group else { panic!("expected camera Group") };
            let Node::Group { children: rc, .. } = &children[0] else { panic!("expected run Group") };
            assert_eq!(rc.len(), 1, "run -> exactly one combined Path (counters need one path)");
            let Node::Path { segs, .. } = &rc[0] else { panic!("expected a Path") };
            assert!(matches!(segs.first(), Some(Seg::Move { .. })), "Path must start with Move");
            assert!(segs.iter().any(|s| !matches!(s, Seg::Move { .. } | Seg::Close)), "nonzero extent");
            segs.iter().filter(|s| matches!(s, Seg::Move { .. })).count()
        }
        let n_toi = run_path_subpaths(&out);
        assert!(n_toi >= 3, "expected >=3 contours for \"Tôi\", got {n_toi}");
        // The diacritic genuinely survives: "Tôi" (circumflex) yields MORE contours than "Toi".
        let plain = lower_text_block(&block(vec![run("Toi", "big")], 900.0), &fonts, 30.0, 1080.0, 1920.0);
        let n_plain = run_path_subpaths(&plain);
        assert!(n_toi > n_plain, "circumflex must add contours: Tôi={n_toi} vs Toi={n_plain}");

        assert!(ir::is_lowered(&CompNode::Leaf(Box::new(out))));
    }

    #[test]
    fn mixed_size_line_shares_one_baseline() {
        // wide enough that both runs land on the same line
        let tb = block(vec![run("small", "small"), run("BIG", "huge")], 3000.0);
        let fonts = font_set();
        let out = lower_text_block(&tb, &fonts, 30.0, 1080.0, 1920.0);

        let run_groups = match &out {
            Node::Group { children, .. } => children,
            _ => panic!("expected a camera Group"),
        };
        assert_eq!(run_groups.len(), 2, "both runs should share one line");

        let baseline_ty = |n: &Node| match n {
            Node::Group { transform: Some(Xform { ty: Val::Num(v), .. }), .. } => *v,
            _ => panic!("expected a run Group with a numeric ty"),
        };
        let ty_small = baseline_ty(&run_groups[0]);
        let ty_big = baseline_ty(&run_groups[1]);
        assert!(
            (ty_small - ty_big).abs() < 1e-3,
            "small run baseline ({ty_small}) should equal big run baseline ({ty_big})"
        );
    }

    fn char_run(text: &str, size_class: &str, preset: &str, stagger: Option<f32>) -> TextRun {
        TextRun {
            text: text.to_string(),
            size_class: size_class.to_string(),
            fill: Some("#000000".to_string()),
            anims: vec![Anim {
                target: AnimTarget::Char,
                preset: preset.to_string(),
                origin: "baseline".to_string(),
                stagger,
            }],
            t_in: 0.0,
        }
    }

    fn block_target_run(text: &str, size_class: &str, preset: &str) -> TextRun {
        TextRun {
            text: text.to_string(),
            size_class: size_class.to_string(),
            fill: Some("#000000".to_string()),
            anims: vec![Anim {
                target: AnimTarget::Block,
                preset: preset.to_string(),
                origin: "baseline".to_string(),
                stagger: None,
            }],
            t_in: 0.0,
        }
    }

    #[test]
    fn block_target_scale_pivots_about_block_ink_center_not_baseline() {
        // regression for the block-target pivot bug: pivy must come from the block's
        // ink-bbox vertical center (block space), not the baseline-relative
        // `origin_pivot_y` (which is 0 for "baseline" and would pivot about the block's
        // top edge instead of its center for a SCALE preset).
        let tb = block(vec![block_target_run("Tôi", "big", "zoomIn")], 900.0);
        let fonts = font_set();
        let out = lower_text_block(&tb, &fonts, 30.0, 1080.0, 1920.0);

        // camera Group -> [block-anim Group] -> run Groups
        let block_children = match &out {
            Node::Group { children, .. } => children,
            _ => panic!("expected a camera Group"),
        };
        assert_eq!(block_children.len(), 1, "block-target anim should wrap in exactly one Group");
        let (block_xform, run_groups) = match &block_children[0] {
            Node::Group { transform: Some(x), children, .. } => (x, children),
            _ => panic!("expected the block-anim Group with a transform"),
        };

        // recompute the block's ink bbox in block space (same space the run Groups'
        // `ty = bl` transforms place their content in) the way `lower_text_block` does,
        // by reading straight off the run Group's placement + glyph paths, to find the
        // expected ink-center pivot.
        let (rx, ry) = match &run_groups[0] {
            Node::Group { transform: Some(Xform { tx: Val::Num(tx), ty: Val::Num(ty), .. }), .. } => (*tx, *ty),
            _ => panic!("expected a run Group with a numeric transform"),
        };
        let glyph_paths = match &run_groups[0] {
            Node::Group { children, .. } => children,
            _ => unreachable!(),
        };
        let mut mnx = f32::INFINITY;
        let mut mny = f32::INFINITY;
        let mut mxx = f32::NEG_INFINITY;
        let mut mxy = f32::NEG_INFINITY;
        for p in glyph_paths {
            let Node::Path { segs, .. } = p else { panic!("expected glyph Path") };
            let ev = |v: &Val| expr::eval(v, 0.0, 30.0);
            for s in segs {
                let pts: Vec<(f32, f32)> = match s {
                    Seg::Move { x, y } | Seg::Line { x, y } => vec![(ev(x), ev(y))],
                    Seg::Quad { cx, cy, x, y } => vec![(ev(cx), ev(cy)), (ev(x), ev(y))],
                    Seg::Cubic { c1x, c1y, c2x, c2y, x, y } => vec![(ev(c1x), ev(c1y)), (ev(c2x), ev(c2y)), (ev(x), ev(y))],
                    Seg::Close => vec![],
                };
                for (x, y) in pts {
                    mnx = mnx.min(rx + x);
                    mny = mny.min(ry + y);
                    mxx = mxx.max(rx + x);
                    mxy = mxy.max(ry + y);
                }
            }
        }
        let expected_pivx = (mnx + mxx) / 2.0;
        let expected_pivy = (mny + mxy) / 2.0;

        // world position of the ink center under the block xform (S*p + T) should stay
        // fixed (== the pivot) at every frame, since it's the scale's fixed point.
        for frame in [0.0f32, 3.0, 100.0] {
            let sx = expr::eval(&block_xform.sx, frame, 30.0);
            let sy = expr::eval(&block_xform.sy, frame, 30.0);
            let tx = expr::eval(&block_xform.tx, frame, 30.0);
            let ty = expr::eval(&block_xform.ty, frame, 30.0);
            let world_x = sx * expected_pivx + tx;
            let world_y = sy * expected_pivy + ty;
            assert!(
                (world_x - expected_pivx).abs() < 1e-2,
                "frame {frame}: block ink center x should stay fixed at {expected_pivx}, got {world_x} (sx={sx} tx={tx})"
            );
            assert!(
                (world_y - expected_pivy).abs() < 1e-2,
                "frame {frame}: block ink center y should stay fixed at {expected_pivy}, got {world_y} (sy={sy} ty={ty})"
            );
        }

        // sanity: the scale is actually animating (not identity throughout), otherwise the
        // "stays fixed" assertion above would be vacuously true.
        let sx0 = expr::eval(&block_xform.sx, 0.0, 30.0);
        let sx_late = expr::eval(&block_xform.sx, 100.0, 30.0);
        assert!((sx0 - sx_late).abs() > 0.1, "expected the block scale to animate, got sx0={sx0} sx_late={sx_late}");
    }

    #[test]
    fn char_target_anim_explodes_to_one_group_per_glyph_with_non_constant_transform() {
        let tb = block(vec![char_run("Tôi", "big", "fadeUp", None)], 900.0);
        let fonts = font_set();
        let out = lower_text_block(&tb, &fonts, 30.0, 1080.0, 1920.0);

        let run_groups = match &out {
            Node::Group { children, .. } => children,
            _ => panic!("expected a camera Group"),
        };
        let glyph_groups = match &run_groups[0] {
            Node::Group { children, .. } => children,
            _ => panic!("expected a run Group"),
        };

        // "Tôi" shapes to 3 glyphs (T, ô, i) — one Group per glyph, not per contour.
        assert_eq!(glyph_groups.len(), 3, "expected one Group per glyph, got {}", glyph_groups.len());

        for g in glyph_groups {
            match g {
                Node::Group { transform: Some(x), opacity, children, .. } => {
                    assert!(!children.is_empty(), "each glyph Group should have >=1 glyph Path");
                    let ty0 = expr::eval(&x.ty, 0.0, 30.0);
                    let ty_late = expr::eval(&x.ty, 100.0, 30.0);
                    let a0 = expr::eval(opacity, 0.0, 30.0);
                    let a_late = expr::eval(opacity, 100.0, 30.0);
                    assert!(
                        (ty0 - ty_late).abs() > 1.0 || (a0 - a_late).abs() > 0.1,
                        "glyph transform should be non-constant across frames (ty0={ty0} ty_late={ty_late} a0={a0} a_late={a_late})"
                    );
                }
                _ => panic!("expected a glyph Group with a transform"),
            }
        }
    }

    #[test]
    fn stagger_offsets_later_chars_start_later() {
        let tb = block(vec![char_run("Tôi", "big", "fadeUp", Some(6.0))], 900.0);
        let fonts = font_set();
        let out = lower_text_block(&tb, &fonts, 30.0, 1080.0, 1920.0);

        let run_groups = match &out {
            Node::Group { children, .. } => children,
            _ => panic!("expected a camera Group"),
        };
        let glyph_groups = match &run_groups[0] {
            Node::Group { children, .. } => children,
            _ => panic!("expected a run Group"),
        };
        assert_eq!(glyph_groups.len(), 3);

        let opacity_at = |n: &Node, frame: f32| match n {
            Node::Group { opacity, .. } => expr::eval(opacity, frame, 30.0),
            _ => panic!("expected a glyph Group"),
        };

        // at a mid-entrance frame, the first (unstaggered) glyph should be further along
        // (more opaque) than the third (staggered by 2*6=12 frames).
        let mid_frame = 3.0;
        let a_first = opacity_at(&glyph_groups[0], mid_frame);
        let a_last = opacity_at(&glyph_groups[2], mid_frame);
        assert!(
            a_first > a_last,
            "unstaggered first glyph (a={a_first}) should be more visible than the staggered third glyph (a={a_last}) at frame {mid_frame}"
        );
    }
}
