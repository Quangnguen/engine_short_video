use crate::font::{Font, PlacedGlyph};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

#[derive(Clone, Debug, PartialEq)]
pub enum PathSeg {
    Move { x: f32, y: f32 },
    Line { x: f32, y: f32 },
    Quad { cx: f32, cy: f32, x: f32, y: f32 },
    Cubic { c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32 },
    Close,
}

#[derive(Clone, Debug)]
pub struct Contour {
    pub segs: Vec<PathSeg>,
}

/// A ttf-parser OutlineBuilder that emits scaled, Y-flipped, translated PathSegs.
/// Each `move_to` starts a new contour. `scale` = size/upem; `(tx,ty)` = glyph pen position.
struct Pen {
    contours: Vec<Contour>,
    cur: Vec<PathSeg>,
    scale: f32,
    tx: f32,
    ty: f32,
}
impl Pen {
    fn px(&self, x: f32, y: f32) -> (f32, f32) {
        (self.tx + x * self.scale, self.ty - y * self.scale) // flip Y to screen space
    }
    fn flush(&mut self) {
        if !self.cur.is_empty() {
            self.contours.push(Contour { segs: std::mem::take(&mut self.cur) });
        }
    }
}
impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        let (x, y) = self.px(x, y);
        self.cur.push(PathSeg::Move { x, y });
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.px(x, y);
        self.cur.push(PathSeg::Line { x, y });
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy) = self.px(cx, cy);
        let (x, y) = self.px(x, y);
        self.cur.push(PathSeg::Quad { cx, cy, x, y });
    }
    fn curve_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        let (c1x, c1y) = self.px(c1x, c1y);
        let (c2x, c2y) = self.px(c2x, c2y);
        let (x, y) = self.px(x, y);
        self.cur.push(PathSeg::Cubic { c1x, c1y, c2x, c2y, x, y });
    }
    fn close(&mut self) {
        self.cur.push(PathSeg::Close);
    }
}

/// Outline each placed glyph to contours in screen-space px. `font` is re-parsed here (cheap).
pub fn outline_run(font: &Font, glyphs: &[PlacedGlyph], size: f32) -> Vec<Contour> {
    let face: Face = font.parse_face();
    let scale = size / face.units_per_em() as f32;
    let mut all = Vec::new();
    for g in glyphs {
        let mut pen = Pen { contours: Vec::new(), cur: Vec::new(), scale, tx: g.x, ty: g.y };
        face.outline_glyph(GlyphId(g.gid), &mut pen);
        pen.flush();
        all.append(&mut pen.contours);
    }
    all
}
