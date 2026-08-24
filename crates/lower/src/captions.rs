//! Lower a `CompNode::Captions` → TikTok/CapCut karaoke caption nodes (the Rust port of
//! `tools/caption_engine.py`). Words are grouped into phrase chunks; each chunk gets ONE rounded
//! fit-polygon box that HUGS its wrapped lines (convex corners round outward, notch corners round
//! inward — the concave CapCut curve) plus per-word glyph `Path`s whose `opacity` is a karaoke
//! expr (upcoming words dimmed → brighten when spoken, whole chunk trapezoid-fades in/out).
//!
//! This is the compose/lower layer (WASM-safe): measurement reuses `typography` (the same font the
//! renderer draws with), so boxes/words align exactly with the drawn glyphs. Once lowered, the
//! Scene is pure `Path` geometry — the renderer needs no font.

use expr::{Expr, Val};
use ir::comp::{CaptionStyle, CaptionWord, CaptionsComp};
use ir::scene::{ColorVal, Fill, Node, Seg};
use typography::font::Font;
use typography::outline::{outline_run, PathSeg};

const FADE_DUR: f32 = 0.22; // chunk trapezoid fade in/out (s)
const WORD_DUR: f32 = 0.12; // per-word karaoke reveal (s)

// --- expr helpers (build the per-frame opacity formulas) --------------------------------------
fn num(n: f32) -> Val {
    Val::Num(n)
}
fn frame() -> Val {
    Val::Expr(Box::new(Expr::Frame))
}
fn op(name: &str, args: Vec<Val>) -> Val {
    Val::Expr(Box::new(Expr::Op { op: name.to_string(), args }))
}
/// 0 → 1 linearly over [from_f, from_f + dur_f], clamped.
fn ramp(from_f: f32, dur_f: f32) -> Val {
    op("clamp", vec![op("mul", vec![op("sub", vec![frame(), num(from_f)]), num(1.0 / dur_f)]), num(0.0), num(1.0)])
}
/// Trapezoid: fade in over df, hold, fade out over df.
fn window_env(cs_f: f32, ce_f: f32, df: f32) -> Val {
    let up = ramp(cs_f, df);
    let down = op("clamp", vec![op("mul", vec![op("sub", vec![num(ce_f), frame()]), num(1.0 / df)]), num(0.0), num(1.0)]);
    op("min", vec![up, down])
}
/// FADE (dim, upcoming) → 1.0 (spoken), ramped over wdf.
fn word_reveal(reveal_f: f32, wdf: f32, fade: f32) -> Val {
    op("add", vec![num(fade), op("mul", vec![num(1.0 - fade), ramp(reveal_f, wdf)])])
}

// --- geometry: rounded fit polygon ------------------------------------------------------------
fn normv(dx: f32, dy: f32) -> (f32, f32) {
    let d = (dx * dx + dy * dy).sqrt();
    if d == 0.0 { (0.0, 0.0) } else { (dx / d, dy / d) }
}

/// Closed polygon → segs with every corner rounded by a quad through the vertex (radius clamped
/// per-corner to ≤ half the shorter adjacent edge). Convex rounds outward, reflex rounds inward.
fn rounded_poly(verts: &[(f32, f32)], r: f32) -> Vec<Seg> {
    let n = verts.len();
    let round2 = |x: f32| (x * 100.0).round() / 100.0;
    let mut pts: Vec<((f32, f32), (f32, f32), (f32, f32))> = Vec::with_capacity(n);
    for i in 0..n {
        let p = verts[(i + n - 1) % n];
        let v = verts[i];
        let nx = verts[(i + 1) % n];
        let din = normv(v.0 - p.0, v.1 - p.1);
        let dout = normv(nx.0 - v.0, nx.1 - v.1);
        let ri = r
            .min(0.5 * ((v.0 - p.0).hypot(v.1 - p.1)))
            .min(0.5 * ((nx.0 - v.0).hypot(nx.1 - v.1)));
        let before = (v.0 - din.0 * ri, v.1 - din.1 * ri);
        let after = (v.0 + dout.0 * ri, v.1 + dout.1 * ri);
        pts.push((before, v, after));
    }
    let mut segs = Vec::new();
    segs.push(Seg::Move { x: num(round2(pts[0].2 .0)), y: num(round2(pts[0].2 .1)) });
    for i in 1..=n {
        let (before, v, after) = pts[i % n];
        segs.push(Seg::Line { x: num(round2(before.0)), y: num(round2(before.1)) });
        segs.push(Seg::Quad {
            cx: num(round2(v.0)),
            cy: num(round2(v.1)),
            x: num(round2(after.0)),
            y: num(round2(after.1)),
        });
    }
    segs.push(Seg::Close);
    segs
}

/// rows: (half_width, top_y), contiguous by `row_h`, centered at cx → merged outline verts (CW).
fn box_outline(rows: &[(f32, f32)], cx: f32, row_h: f32) -> Vec<(f32, f32)> {
    let n = rows.len();
    let mut v: Vec<(f32, f32)> = vec![(cx - rows[0].0, rows[0].1), (cx + rows[0].0, rows[0].1)];
    for i in 0..n {
        let (hw, top) = rows[i];
        let bot = top + row_h;
        v.push((cx + hw, bot));
        if i < n - 1 && rows[i + 1].0 != hw {
            v.push((cx + rows[i + 1].0, bot));
        }
    }
    v.push((cx - rows[n - 1].0, rows[n - 1].1 + row_h));
    for i in (0..n).rev() {
        let (hw, top) = rows[i];
        v.push((cx - hw, top));
        if i > 0 && rows[i - 1].0 != hw {
            v.push((cx - rows[i - 1].0, top));
        }
    }
    let mut out: Vec<(f32, f32)> = Vec::new();
    for p in v {
        if out.last().map_or(true, |l: &(f32, f32)| (p.0 - l.0).abs() > 0.01 || (p.1 - l.1).abs() > 0.01) {
            out.push(p);
        }
    }
    if out.len() > 1 {
        let (f, l) = (out[0], out[out.len() - 1]);
        if (f.0 - l.0).abs() < 0.01 && (f.1 - l.1).abs() < 0.01 {
            out.pop();
        }
    }
    out
}

// --- chunking / wrapping ----------------------------------------------------------------------
fn chunk_words(words: &[CaptionWord], st: &CaptionStyle) -> Vec<Vec<CaptionWord>> {
    let mut chunks: Vec<Vec<CaptionWord>> = Vec::new();
    let mut cur: Vec<CaptionWord> = Vec::new();
    for wd in words {
        if !cur.is_empty()
            && (cur.len() >= st.max_words || wd.start - cur.last().unwrap().end > st.gap_split)
        {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push(wd.clone());
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    let mut i = 0;
    while i < chunks.len() {
        if chunks[i].len() < st.min_words && chunks.len() > 1 {
            if i > 0 {
                let moved = chunks.remove(i);
                chunks[i - 1].extend(moved);
            } else {
                let moved = chunks.remove(i);
                let mut merged = moved;
                merged.extend(std::mem::take(&mut chunks[0]));
                chunks[0] = merged;
            }
            continue;
        }
        i += 1;
    }
    chunks
}

/// Greedy-wrap a chunk into lines whose measured width ≤ max_text_w.
fn wrap<'a>(
    ch: &'a [CaptionWord],
    word_w: &dyn Fn(&str) -> f32,
    space_w: f32,
    max_w: f32,
) -> Vec<Vec<&'a CaptionWord>> {
    let mut lines: Vec<Vec<&CaptionWord>> = Vec::new();
    let mut cur: Vec<&CaptionWord> = Vec::new();
    let mut w = 0.0f32;
    for wd in ch {
        let ww = word_w(&wd.text);
        let mut add = ww + if cur.is_empty() { 0.0 } else { space_w };
        if !cur.is_empty() && w + add > max_w {
            lines.push(std::mem::take(&mut cur));
            w = 0.0;
            add = ww;
        }
        cur.push(wd);
        w += add;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn map_seg(p: &PathSeg, tx: f32, ty: f32) -> Seg {
    match *p {
        PathSeg::Move { x, y } => Seg::Move { x: num(x + tx), y: num(y + ty) },
        PathSeg::Line { x, y } => Seg::Line { x: num(x + tx), y: num(y + ty) },
        PathSeg::Quad { cx, cy, x, y } => Seg::Quad { cx: num(cx + tx), cy: num(cy + ty), x: num(x + tx), y: num(y + ty) },
        PathSeg::Cubic { c1x, c1y, c2x, c2y, x, y } => Seg::Cubic {
            c1x: num(c1x + tx),
            c1y: num(c1y + ty),
            c2x: num(c2x + tx),
            c2y: num(c2y + ty),
            x: num(x + tx),
            y: num(y + ty),
        },
        PathSeg::Close => Seg::Close,
    }
}

/// Per-chunk timeline windows + joined phrase text (visual-timeline metadata). Mirrors
/// `lower_captions`' chunk windowing so the regions line up with what renders.
pub fn caption_chunks(cap: &CaptionsComp) -> Vec<(f32, f32, String)> {
    let chunks = chunk_words(&cap.words, &cap.style);
    let mut out = Vec::with_capacity(chunks.len());
    for (ci, ch) in chunks.iter().enumerate() {
        let c_start = ch[0].start;
        let nxt = if ci + 1 < chunks.len() { chunks[ci + 1][0].start } else { ch.last().unwrap().end + 0.7 };
        let c_end = (ch.last().unwrap().end + 0.55).min(nxt - 0.02);
        let text = ch.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        out.push((c_start, c_end, text));
    }
    out
}

/// Lower a captions comp → the caption Scene subtree: one Path box + per-word glyph Paths per chunk.
pub fn lower_captions(cap: &CaptionsComp, font: &Font, w: f32, _h: f32, fps: f32) -> Vec<Node> {
    let st = &cap.style;
    let row_h = st.size + 2.0 * st.pad_y;
    let word_w = |s: &str| -> f32 { font.shape(s, st.size).iter().map(|g| g.advance).sum() };
    let space_w = word_w(" ");
    let cx = w / 2.0;
    let df = FADE_DUR * fps;
    let wdf = WORD_DUR * fps;

    let chunks = chunk_words(&cap.words, st);
    let mut children: Vec<Node> = Vec::new();

    for (ci, ch) in chunks.iter().enumerate() {
        let c_start = ch[0].start;
        let nxt = if ci + 1 < chunks.len() { chunks[ci + 1][0].start } else { ch.last().unwrap().end + 0.7 };
        let c_end = (ch.last().unwrap().end + 0.55).min(nxt - 0.02);
        let window = window_env(c_start * fps, c_end * fps, df);

        let lines = wrap(ch, &word_w, space_w, st.max_text_w);
        let n = lines.len() as f32;
        let top0 = st.block_center - (row_h * n) / 2.0;

        let mut rows: Vec<(f32, f32)> = Vec::new();
        let mut word_nodes: Vec<Node> = Vec::new();
        for (li, ln) in lines.iter().enumerate() {
            let line_w: f32 = ln.iter().map(|wd| word_w(&wd.text)).sum::<f32>() + space_w * (ln.len() as f32 - 1.0);
            let half_w = line_w / 2.0 + st.pad_x;
            let row_top = top0 + li as f32 * row_h;
            rows.push((half_w, row_top));
            let baseline = row_top + st.pad_y + st.size * 0.76;
            let mut x = cx - line_w / 2.0;
            for wd in ln {
                let glyphs = font.shape(&wd.text, st.size);
                let contours = outline_run(font, &glyphs, st.size);
                let segs: Vec<Seg> = contours.iter().flat_map(|c| c.segs.iter().map(|p| map_seg(p, x, baseline))).collect();
                let opacity = op("mul", vec![window.clone(), word_reveal(wd.start * fps, wdf, st.fade)]);
                word_nodes.push(Node::Path {
                    segs,
                    fill: Some(Fill::Solid { color: ColorVal::Static(st.dark.clone()) }),
                    stroke: None,
                    opacity,
                    transform: None,
                });
                x += word_w(&wd.text) + space_w;
            }
        }
        let box_node = Node::Path {
            segs: rounded_poly(&box_outline(&rows, cx, row_h), st.radius),
            fill: Some(Fill::Solid { color: ColorVal::Static(st.yellow.clone()) }),
            stroke: None,
            opacity: window,
            transform: None,
        };
        children.push(box_node);
        children.extend(word_nodes);
    }
    children
}
