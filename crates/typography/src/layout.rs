use crate::font::Font;

#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    Head,
    Center,
    Tail,
    Ascent,
    Cap,
    Meanline,
    Baseline,
    Descent,
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub scale: f32,
    pub cx: f32,
    pub cy: f32,
}

/// Fraction 0..1 down the em box (0 = ascent/top, 1 = descent/bottom) for the anchor.
/// Head/Center/Tail are box thirds (0/.5/1); the typographic lines resolve from metrics.
pub fn anchor_fraction(font: &Font, anchor: Anchor) -> f32 {
    let m = font.metrics(1000.0);         // size-independent ratios
    let box_h = m.ascent + m.descent;     // ascent..descent total
    let frac = |dist_from_ascent: f32| (dist_from_ascent / box_h).clamp(0.0, 1.0);
    match anchor {
        Anchor::Head | Anchor::Ascent => 0.0,
        Anchor::Center => 0.5,
        Anchor::Tail | Anchor::Descent => 1.0,
        Anchor::Cap => frac(m.ascent - m.cap_height),      // cap line below ascent
        Anchor::Meanline => frac(m.ascent - m.x_height),   // x-height line
        Anchor::Baseline => frac(m.ascent),                // baseline = ascent below the top
    }
}

/// Per-line scale to hit `target` width from `natural`, clamped to [min, max].
pub fn justify_scale(natural: f32, target: f32, min: f32, max: f32) -> f32 {
    if natural <= 0.0 {
        return 1.0;
    }
    (target / natural).clamp(min, max)
}

/// Fit a world bbox (x0,y0,x1,y1) into a frame minus `pad`, centered.
pub fn fit_bbox(bbox: (f32, f32, f32, f32), fw: f32, fh: f32, pad: f32) -> Camera {
    let bw = (bbox.2 - bbox.0).max(1.0);
    let bh = (bbox.3 - bbox.1).max(1.0);
    Camera {
        scale: ((fw - 2.0 * pad) / bw).min((fh - 2.0 * pad) / bh),
        cx: (bbox.0 + bbox.2) / 2.0,
        cy: (bbox.1 + bbox.3) / 2.0,
    }
}
