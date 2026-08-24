//! Path building + paint (fill/stroke/gradient/color) for `ir::scene` nodes.
//! Ported from `projects/mintube/poc/render-poc/renderer/src/draw.rs`, adapted to
//! consume `ir::scene::{Fill, Stroke, ColorVal, Seg}` and `expr::eval` instead of the
//! render-poc's own `ir`/`expr` modules.

use expr::{eval, Val};
use ir::scene::{ColorVal, Fill, GradStop, Seg, Stroke};
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint,
    Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, SpreadMode,
    Stroke as SkStroke, Transform,
};

/// Parse a `#RRGGBB` or `#RRGGBBAA` hex string into a tiny-skia `Color`. Malformed
/// channels fall back to 0 rather than panicking.
pub fn hex(s: &str) -> Color {
    let s = s.trim_start_matches('#');
    let n = |i: usize| u8::from_str_radix(s.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    let a = if s.len() >= 8 { n(6) } else { 255 };
    Color::from_rgba8(n(0), n(2), n(4), a)
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    p.set_color(c);
    p
}

fn stroke_of(sk: &Stroke, frame: f32, fps: f32) -> SkStroke {
    let dash = if sk.dash.is_empty() {
        None
    } else {
        tiny_skia::StrokeDash::new(sk.dash.clone(), eval(&sk.dash_offset, frame, fps))
    };
    SkStroke {
        width: sk.width,
        line_cap: if sk.cap == "round" { LineCap::Round } else { LineCap::Butt },
        line_join: if sk.join == "round" { LineJoin::Round } else { LineJoin::Miter },
        dash,
        ..Default::default()
    }
}

pub fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if r <= 0.0 {
        return PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?).into();
    }
    let k = r * 0.5523;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn circle_path(cx: f32, cy: f32, r: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    pb.finish()
}

pub fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.push_oval(Rect::from_xywh(cx - rx, cy - ry, rx * 2.0, ry * 2.0)?);
    pb.finish()
}

/// Build a path from segments, evaluating every point at `frame`. Returns `None` for
/// empty/degenerate segment lists (e.g. no segs, or a lone `move` with no follow-up) —
/// callers must handle the no-op case.
pub fn build_path(segs: &[Seg], frame: f32, fps: f32) -> Option<Path> {
    let e = |v: &Val| eval(v, frame, fps);
    let mut pb = PathBuilder::new();
    for s in segs {
        match s {
            Seg::Move { x, y } => pb.move_to(e(x), e(y)),
            Seg::Line { x, y } => pb.line_to(e(x), e(y)),
            Seg::Quad { cx, cy, x, y } => pb.quad_to(e(cx), e(cy), e(x), e(y)),
            Seg::Cubic { c1x, c1y, c2x, c2y, x, y } => {
                pb.cubic_to(e(c1x), e(c1y), e(c2x), e(c2y), e(x), e(y))
            }
            Seg::Close => pb.close(),
        }
    }
    pb.finish()
}

pub fn eval_color(cv: &ColorVal, frame: f32, fps: f32) -> Color {
    match cv {
        ColorVal::Static(h) => hex(h),
        ColorVal::Lerp { from, to, t } => {
            let a = hex(from);
            let b = hex(to);
            let k = eval(t, frame, fps).clamp(0.0, 1.0);
            Color::from_rgba(
                a.red() + (b.red() - a.red()) * k,
                a.green() + (b.green() - a.green()) * k,
                a.blue() + (b.blue() - a.blue()) * k,
                a.alpha() + (b.alpha() - a.alpha()) * k,
            )
            .unwrap()
        }
    }
}

fn grad_stops(stops: &[GradStop]) -> Vec<GradientStop> {
    stops.iter().map(|s| GradientStop::new(s.offset, hex(&s.color))).collect()
}

/// Build the fill `Paint` for a `Fill` at `frame`, with `opacity` folded into solid alpha.
fn fill_paint<'a>(f: &Fill, frame: f32, fps: f32, opacity: f32) -> Option<Paint<'a>> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    match f {
        Fill::Solid { color } => {
            let mut c = eval_color(color, frame, fps);
            c.set_alpha(c.alpha() * opacity);
            p.set_color(c);
        }
        Fill::Linear { stops, x1, y1, x2, y2 } => {
            let e = |v| eval(v, frame, fps);
            p.shader = LinearGradient::new(
                Point::from_xy(e(x1), e(y1)),
                Point::from_xy(e(x2), e(y2)),
                grad_stops(stops),
                SpreadMode::Pad,
                Transform::identity(),
            )?;
        }
        Fill::Radial { stops, cx, cy, r } => {
            let e = |v| eval(v, frame, fps);
            let c = Point::from_xy(e(cx), e(cy));
            p.shader = RadialGradient::new(c, c, e(r), grad_stops(stops), SpreadMode::Pad, Transform::identity())?;
        }
    }
    Some(p)
}

/// Rasterize a clip path (in local space, under transform `t`) into a full-canvas `Mask`.
pub fn build_mask(w: u32, h: u32, segs: &[Seg], t: Transform, frame: f32, fps: f32) -> Option<Mask> {
    let path = build_path(segs, frame, fps)?;
    let mut mask = Mask::new(w, h)?;
    mask.fill_path(&path, FillRule::Winding, true, t);
    Some(mask)
}

/// `opacity` in [0,1] multiplies both fill and stroke alpha.
#[allow(clippy::too_many_arguments)]
pub fn paint_path(
    pm: &mut Pixmap,
    path: &Path,
    fill: &Option<Fill>,
    stroke: &Option<Stroke>,
    t: Transform,
    opacity: f32,
    frame: f32,
    fps: f32,
    mask: Option<&Mask>,
) {
    if let Some(f) = fill {
        if let Some(p) = fill_paint(f, frame, fps, opacity) {
            // gradient coords are in the same local space as the path; the path transform `t`
            // is applied at fill time, so the shader stays in local coords.
            pm.fill_path(path, &p, FillRule::Winding, t, mask);
        }
    }
    if let Some(sk) = stroke {
        let mut c = eval_color(&sk.color, frame, fps);
        c.set_alpha(c.alpha() * opacity);
        pm.stroke_path(path, &paint(c), &stroke_of(sk, frame, fps), t, mask);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parses_rgb_and_rgba() {
        let c = hex("#FF0000");
        assert_eq!((c.red() * 255.0).round() as u8, 255);
        assert_eq!((c.green() * 255.0).round() as u8, 0);
        let c2 = hex("#00FF0080");
        assert!((c2.alpha() - 0.5).abs() < 0.01);
    }

    #[test]
    fn color_lerp_midpoint_is_halfway() {
        let cv = ColorVal::Lerp { from: "#000000".into(), to: "#FFFFFF".into(), t: Val::Num(0.5) };
        let c = eval_color(&cv, 0.0, 30.0);
        let g = (c.red() * 255.0).round() as u8;
        assert!((120..=136).contains(&g), "expected ~128 grey, got {g}");
    }

    #[test]
    fn build_path_empty_segs_returns_none_without_panic() {
        assert!(build_path(&[], 0.0, 30.0).is_none());
    }

    #[test]
    fn build_path_lone_move_returns_none_without_panic() {
        let segs = vec![Seg::Move { x: expr::v0(), y: expr::v0() }];
        assert!(build_path(&segs, 0.0, 30.0).is_none());
    }

    #[test]
    fn linear_gradient_renders_left_to_right() {
        // horizontal black->white gradient across a 64px rect; left edge dark, right edge light.
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#7F7F7F",
          "root":{"type":"rect","x":0,"y":0,"w":64,"h":64,
            "fill":{"paint":"linear","x1":0,"y1":0,"x2":64,"y2":0,
                    "stops":[{"offset":0,"color":"#000000"},{"offset":1,"color":"#FFFFFF"}]}}}"##;
        let s: ir::scene::Scene = serde_json::from_str(j).unwrap();
        let pm = crate::render_scene(&s, 0.0);
        let left = pm.pixel(3, 32).unwrap();
        let right = pm.pixel(60, 32).unwrap();
        assert!(left.red() < 60 && right.red() > 200, "gradient L={:?} R={:?}", left, right);
    }

    #[test]
    fn radial_gradient_renders_center_to_edge() {
        let j = r##"{"fps":30,"width":64,"height":64,"bg":"#7F7F7F",
          "root":{"type":"rect","x":0,"y":0,"w":64,"h":64,
            "fill":{"paint":"radial","cx":32,"cy":32,"r":32,
                    "stops":[{"offset":0,"color":"#FFFFFF"},{"offset":1,"color":"#000000"}]}}}"##;
        let s: ir::scene::Scene = serde_json::from_str(j).unwrap();
        let pm = crate::render_scene(&s, 0.0);
        let center = pm.pixel(32, 32).unwrap();
        let edge = pm.pixel(2, 32).unwrap();
        assert!(center.red() > 200 && edge.red() < 60, "gradient C={:?} E={:?}", center, edge);
    }

    #[test]
    fn dash_offset_hides_then_reveals_stroke() {
        let scene = |off: f32| {
            format!(
                r##"{{"fps":30,"width":100,"height":20,"bg":"#000000",
          "root":{{"type":"path","segs":[{{"c":"move","x":10,"y":10}},{{"c":"line","x":90,"y":10}}],
            "stroke":{{"color":"#FFFFFF","width":6,"dash":[100,100],"dashOffset":{off}}}}}}}"##,
                off = off
            )
        };
        let render = |off: f32| {
            let s: ir::scene::Scene = serde_json::from_str(&scene(off)).unwrap();
            let pm = crate::render_scene(&s, 0.0);
            pm.pixel(50, 10).unwrap().red()
        };
        assert!(render(100.0) < 40, "offset 100 should hide the line");
        assert!(render(0.0) > 200, "offset 0 should draw the line");
    }
}

/// Draw a pre-decoded image `Pixmap` scaled into the placed rect (x,y,w,h) per `fit`,
/// composed with `t`, at `alpha`, clipped by `clip`. Decoding (uri → Pixmap) happens in
/// the daemon (the media map), so the renderer stays pure/tiny-skia-only.
///
/// fit: "cover" (fill+center-crop, default) · "contain" (letterbox) · "fill" (stretch) ·
///      "top" (cover, top-anchored). NOTE: cover/top can overflow a sub-rect; our card use
///      is full-frame (overflow clips to the pixmap), so this is safe for now.
#[allow(clippy::too_many_arguments)]
pub fn draw_image(
    pm: &mut Pixmap,
    img: &Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fit: &str,
    t: Transform,
    alpha: f32,
    clip: Option<&Mask>,
) {
    let iw = img.width() as f32;
    let ih = img.height() as f32;
    if iw <= 0.0 || ih <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let (sx, sy, ox, oy) = match fit {
        "contain" => {
            let s = (w / iw).min(h / ih);
            (s, s, x + (w - iw * s) / 2.0, y + (h - ih * s) / 2.0)
        }
        "fill" => (w / iw, h / ih, x, y),
        "top" => {
            let s = (w / iw).max(h / ih);
            (s, s, x + (w - iw * s) / 2.0, y)
        }
        _ => {
            // cover
            let s = (w / iw).max(h / ih);
            (s, s, x + (w - iw * s) / 2.0, y + (h - ih * s) / 2.0)
        }
    };
    // source pixmap (native px) -> placed rect -> node transform
    let m = t
        .pre_concat(Transform::from_translate(ox, oy))
        .pre_concat(Transform::from_scale(sx, sy));
    let paint = PixmapPaint {
        opacity: alpha.clamp(0.0, 1.0),
        blend_mode: tiny_skia::BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    pm.draw_pixmap(0, 0, img.as_ref(), &paint, m, clip);
}
