//! Kinetic-text animation presets: parametric `expr` transforms (functions of frame),
//! ported from `projects/mintube/poc/kinetic-text-poc/kinetic_text.py`'s `PRESETS` table
//! and `origin_world_y`/`word_tile` pivot handling.
//!
//! Every preset here is pure and deterministic: it builds `expr::Val` trees (`Timing`/`Op`)
//! — it never bakes a number that depends on the current frame. The Scene stays parametric.
//!
//! STARTER set (5 of the poc's ~20): `fadeIn`, `fadeUp`, `slideUp`, `zoomIn`, `backInUp`.
//! DEFERRED (follow-up work, not built here): `fadeDown/Left/Right`, `riseFromLine`,
//! `zoomPunch`, `bounceIn`, `backInDown`, `rotateIn`, `flipInX/Y`, `lightSpeedIn`, `rollIn`,
//! `jackInTheBox`, `tada`, `pulse`. Several of those need a nonzero `rot` (rotation) or
//! `skew`, which the pivot collapse in `apply_origin` below does not support (see its doc).

use expr::{v0, v1, Expr, Val};
use ir::scene::Xform;
use typography::font::Font;
use typography::layout::{anchor_fraction, Anchor};

/// Seconds an entrance animation plays over — ports the poc's `WORD_IN = 0.42`.
pub const ENTRANCE_DUR_SEC: f32 = 0.42;

fn num(n: f32) -> Val {
    Val::Num(n)
}
fn expr_op(op: &str, args: Vec<Val>) -> Val {
    Val::Expr(Box::new(Expr::Op { op: op.to_string(), args }))
}
fn add(a: Val, b: Val) -> Val {
    expr_op("add", vec![a, b])
}
fn sub(a: Val, b: Val) -> Val {
    expr_op("sub", vec![a, b])
}
fn mul(a: Val, b: Val) -> Val {
    expr_op("mul", vec![a, b])
}
fn mix(from: f32, to: f32, t: Val) -> Val {
    expr_op("mix", vec![num(from), num(to), t])
}
fn clamp01(a: Val) -> Val {
    expr_op("clamp", vec![a, num(0.0), num(1.0)])
}

/// Entrance progress `0..1` over `dur` frames, starting at `offset` frames, with `ease`.
/// (This is the "key trick" from the task brief: `Timing{from:0,to:1,dur,ease,offset}`
/// *is* an eased entrance progress — no extra math needed to build it.)
fn timing(dur: f32, ease: &str, offset: f32) -> Val {
    Val::Expr(Box::new(Expr::Timing { from: 0.0, to: 1.0, dur, ease: ease.to_string(), offset }))
}

/// Poc's `fade(e) = clamp(e * 1.5, 0, 1)`, applied to the *raw* (linear, un-eased)
/// progress — entrances fade in faster than they finish translating/scaling.
fn fade(raw: Val) -> Val {
    clamp01(mul(raw, num(1.5)))
}

fn identity_xform() -> Xform {
    Xform { tx: v0(), ty: v0(), rot: v0(), sx: v1(), sy: v1() }
}

/// A preset: `(offset frames, window frames, element font px) -> (transform, opacity)`.
pub type PresetFn = fn(f32, f32, f32) -> (Xform, Val);

/// Panics on an unknown preset name (fine for trusted/authored `Composition` input — the
/// crate's convention throughout this module is to fail fast on schema/authoring errors
/// rather than degrade silently; see also `parse_anchor` below).
pub fn preset(name: &str) -> PresetFn {
    match name {
        "fadeIn" => fade_in,
        "fadeUp" => fade_up,
        "slideUp" => slide_up,
        "zoomIn" => zoom_in,
        "backInUp" => back_in_up,
        other => panic!(
            "unknown anim preset {other:?} (starter set: fadeIn|fadeUp|slideUp|zoomIn|backInUp)"
        ),
    }
}

/// `T(alpha=fade(e))` — no motion, just an entrance fade.
fn fade_in(offset: f32, dur: f32, _px: f32) -> (Xform, Val) {
    let raw = timing(dur, "linear", offset);
    (identity_xform(), fade(raw))
}

/// `T(dy=(1-eo(e))*0.9, alpha=fade(e))` — rises 0.9em from below + fades in.
fn fade_up(offset: f32, dur: f32, px: f32) -> (Xform, Val) {
    let raw = timing(dur, "linear", offset);
    let eo = timing(dur, "easeout", offset);
    let dy = mul(sub(num(1.0), eo), num(0.9 * px));
    (Xform { ty: dy, ..identity_xform() }, fade(raw))
}

/// `T(dy=(1-eo(e))*1.7)` — rises 1.7em from below, no fade (opaque throughout).
fn slide_up(offset: f32, dur: f32, px: f32) -> (Xform, Val) {
    let eo = timing(dur, "easeout", offset);
    let dy = mul(sub(num(1.0), eo), num(1.7 * px));
    (Xform { ty: dy, ..identity_xform() }, v1())
}

/// `T(sx=sy=lerp(.4,1,eo(e)), alpha=fade(e))` — scales up from 40% + fades in.
fn zoom_in(offset: f32, dur: f32, _px: f32) -> (Xform, Val) {
    let raw = timing(dur, "linear", offset);
    let eo = timing(dur, "easeout", offset);
    let s = mix(0.4, 1.0, eo);
    (Xform { sx: s.clone(), sy: s, ..identity_xform() }, fade(raw))
}

/// `T(dy=(1-eob(e))*2.0, sx=sy=lerp(.7,1,eo(e)), alpha=fade(e))` — overshoots up from
/// 2em below with a `backout` ease (slight bounce past 0), plus a gentle scale-up.
fn back_in_up(offset: f32, dur: f32, px: f32) -> (Xform, Val) {
    let raw = timing(dur, "linear", offset);
    let back = timing(dur, "backout", offset);
    let eo = timing(dur, "easeout", offset);
    let dy = mul(sub(num(1.0), back), num(2.0 * px));
    let s = mix(0.7, 1.0, eo);
    (Xform { ty: dy, sx: s.clone(), sy: s, ..identity_xform() }, fade(raw))
}

/// Combine multiple simultaneous presets on one element: translations add, scales
/// multiply, opacities multiply — each preset contributes an independent effect.
pub fn compose(entries: Vec<(Xform, Val)>) -> (Xform, Val) {
    let mut it = entries.into_iter();
    let Some(first) = it.next() else { return (identity_xform(), v1()) };
    it.fold(first, |(xa, oa), (xb, ob)| {
        (
            Xform {
                tx: add(xa.tx, xb.tx),
                ty: add(xa.ty, xb.ty),
                rot: add(xa.rot, xb.rot),
                sx: mul(xa.sx, xb.sx),
                sy: mul(xa.sy, xb.sy),
            },
            mul(oa, ob),
        )
    })
}

/// Parse an `Anim.origin` semantic anchor string (see `typography::layout::Anchor`).
/// Panics on an unknown anchor name — same fail-fast convention as `preset` above.
fn parse_anchor(s: &str) -> Anchor {
    match s {
        "head" => Anchor::Head,
        "center" => Anchor::Center,
        "tail" => Anchor::Tail,
        "ascent" => Anchor::Ascent,
        "cap" => Anchor::Cap,
        "meanline" => Anchor::Meanline,
        "baseline" => Anchor::Baseline,
        "descent" => Anchor::Descent,
        other => panic!(
            "unknown anim origin {other:?} (expected head|center|tail|ascent|cap|meanline|baseline|descent)"
        ),
    }
}

/// Vertical pivot in local run px (baseline = 0, +y down) for a semantic origin anchor,
/// at `px` font size. Mirrors the poc's `origin_world_y`: a typographic-line pivot, not
/// an ink-bbox pivot (ink bbox is used only for the horizontal pivot, at the call site).
pub fn origin_pivot_y(font: &Font, origin: &str, px: f32) -> f32 {
    let anchor = parse_anchor(origin);
    let m = font.metrics(px);
    let box_h = m.ascent + m.descent;
    -m.ascent + anchor_fraction(font, anchor) * box_h
}

/// Apply a preset transform "about" a local pivot `(pivx, pivy)`: as if the element's
/// geometry were translated so the pivot sat at local `(0,0)`, the preset's scale/rotate
/// applied, then translated back — ported from the poc's `word_tile` (which centers the
/// tile on the origin line so PIL's centre-pivot transforms hinge there).
///
/// Collapsed algebraically into a single `Xform` rather than three nested groups:
/// `p' = piv + S*(p - piv) + T = S*p + (T + piv*(1 - S))`, i.e. `tx' = tx + pivx*(1-sx)`,
/// `ty' = ty + pivy*(1-sy)`. This is *exact* only because `rot == 0` for every starter
/// preset above (so the linear part is a pure scale, which commutes with translation
/// component-wise); a rotating preset would need `piv` rotated by `sin(rot)/cos(rot)`
/// too, i.e. the fuller translate/rotate/translate nested-group form — deferred along
/// with the rotating presets themselves (see module docs).
pub fn apply_origin(xform: Xform, pivx: f32, pivy: f32) -> Xform {
    let tx = add(xform.tx, mul(num(pivx), sub(num(1.0), xform.sx.clone())));
    let ty = add(xform.ty, mul(num(pivy), sub(num(1.0), xform.sy.clone())));
    Xform { tx, ty, rot: xform.rot, sx: xform.sx, sy: xform.sy }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_up_starts_offset_and_transparent_and_settles_in_place_opaque() {
        let (xform, opacity) = fade_up(0.0, 12.0, 100.0);
        let dy0 = expr::eval(&xform.ty, 0.0, 30.0);
        let a0 = expr::eval(&opacity, 0.0, 30.0);
        assert!(dy0 > 80.0, "frame 0: dy should be near the full 0.9em offset, got {dy0}");
        assert!(a0 < 0.05, "frame 0: should be near-transparent, got {a0}");

        let dy_late = expr::eval(&xform.ty, 100.0, 30.0);
        let a_late = expr::eval(&opacity, 100.0, 30.0);
        assert!(dy_late.abs() < 1e-4, "settled: dy should be ~0, got {dy_late}");
        assert!((a_late - 1.0).abs() < 1e-4, "settled: should be fully opaque, got {a_late}");
    }

    #[test]
    fn zoom_in_scales_up_from_small_to_one() {
        let (xform, opacity) = zoom_in(0.0, 12.0, 100.0);
        let sx0 = expr::eval(&xform.sx, 0.0, 30.0);
        let sx_late = expr::eval(&xform.sx, 100.0, 30.0);
        assert!((sx0 - 0.4).abs() < 1e-4, "frame 0: sx should start at 0.4, got {sx0}");
        assert!((sx_late - 1.0).abs() < 1e-4, "settled: sx should reach 1.0, got {sx_late}");
        assert!(expr::eval(&opacity, 0.0, 30.0) < 0.05);
        assert!((expr::eval(&opacity, 100.0, 30.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn preset_registry_resolves_starter_names_and_panics_on_unknown() {
        for name in ["fadeIn", "fadeUp", "slideUp", "zoomIn", "backInUp"] {
            let _ = preset(name);
        }
    }

    #[test]
    #[should_panic(expected = "unknown anim preset")]
    fn preset_registry_panics_on_unknown_name() {
        preset("flipInX");
    }

    #[test]
    fn apply_origin_leaves_identity_scale_unmoved() {
        // sx==sy==1 (e.g. fadeIn) -> the pivot term vanishes regardless of pivot location.
        let (xform, _) = fade_in(0.0, 12.0, 100.0);
        let out = apply_origin(xform, 500.0, -200.0);
        assert!((expr::eval(&out.tx, 0.0, 30.0) - 0.0).abs() < 1e-4);
        assert!((expr::eval(&out.ty, 0.0, 30.0) - 0.0).abs() < 1e-4);
    }

    #[test]
    fn apply_origin_pins_pivot_during_scale() {
        // zoomIn at frame 0: sx=sy=0.4. A pivot at (100, 50) should NOT move at frame 0
        // (it's the fixed point of the scale); ty should absorb the rest of the shrink.
        let (xform, _) = zoom_in(0.0, 12.0, 100.0);
        let out = apply_origin(xform, 100.0, 50.0);
        let tx0 = expr::eval(&out.tx, 0.0, 30.0);
        let ty0 = expr::eval(&out.ty, 0.0, 30.0);
        // world position of the pivot point at frame 0: sx*pivx + tx should equal pivx.
        let sx0 = 0.4;
        assert!((sx0 * 100.0 + tx0 - 100.0).abs() < 1e-3, "pivot x should stay fixed, got tx={tx0}");
        assert!((sx0 * 50.0 + ty0 - 50.0).abs() < 1e-3, "pivot y should stay fixed, got ty={ty0}");
    }
}
