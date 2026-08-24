pub mod font;
pub mod outline;
pub mod layout;

#[cfg(test)]
pub(crate) fn test_font() -> font::Font {
    font::Font::load(include_bytes!("../assets/BeVietnamPro-Regular.ttf")).expect("load VN font")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metrics_are_sane() {
        let f = test_font();
        let m = f.metrics(100.0);
        assert!(m.ascent > 0.0 && m.descent > 0.0);
        assert!(m.cap_height > m.x_height && m.x_height > 0.0);
        assert!(m.ascent >= m.cap_height);
    }
    #[test]
    fn shapes_latin_advances() {
        let f = test_font();
        let g = f.shape("AV", 100.0);
        assert_eq!(g.len(), 2);
        assert!(g[0].advance > 0.0);
        assert!(g[1].x > g[0].x); // second glyph placed after the first
    }
    #[test]
    fn places_vietnamese_combining_marks() {
        let f = test_font();
        // NOTE: every one of the 90 precomposed Vietnamese letters (Latin Extended
        // Additional, U+1EA0-1EF9) is present in this font's cmap (verified via
        // fonttools), and real HarfBuzz (`hb-shape`) confirms that when a precomposed
        // glyph exists it is always preferred over decomposed mark-attachment — so no
        // *bona fide* Vietnamese grapheme ever exercises this font's runtime GPOS mark
        // placement. To still prove `shape()` reports real GPOS-positioned combining-mark
        // offsets (not naive stacking at the base's origin), we combine a Vietnamese base
        // letter ("ô") with a combining mark the font has no precomposed glyph for
        // (combining ogonek, U+0328): this forces the decomposed base+mark path and
        // exercises the font's "mark" GPOS feature, which yields a nonzero y offset here.
        let g = f.shape("ô\u{0328}", 100.0);
        assert!(!g.is_empty());
        // at least one glyph sits above or below the baseline (mark placement)
        assert!(g.iter().any(|pg| pg.y.abs() > 1.0));
    }
}

#[cfg(test)]
mod outline_tests {
    use super::*;
    use crate::outline::{outline_run, PathSeg};
    #[test]
    fn outlines_a_glyph_to_contours() {
        let f = test_font();
        let g = f.shape("A", 100.0);
        let cs = outline_run(&f, &g, 100.0);
        assert!(!cs.is_empty(), "A should produce >=1 contour");
        // first seg of the first contour is a Move
        assert!(matches!(cs[0].segs.first(), Some(PathSeg::Move { .. })));
        // some geometry has nonzero extent
        let any_line = cs.iter().flat_map(|c| &c.segs).any(|s| !matches!(s, PathSeg::Move{..} | PathSeg::Close));
        assert!(any_line);
    }
    #[test]
    fn second_glyph_is_offset_by_advance() {
        let f = test_font();
        let g = f.shape("II", 100.0); // two identical glyphs
        let cs = outline_run(&f, &g, 100.0);
        // min x of contours belonging to glyph 2 > min x of glyph 1.
        // approximate: overall min x of all contours < the advance, and max x > advance.
        let xs: Vec<f32> = cs.iter().flat_map(|c| c.segs.iter().filter_map(seg_x)).collect();
        let minx = xs.iter().cloned().fold(f32::INFINITY, f32::min);
        let maxx = xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(maxx - minx > g[0].advance * 0.5, "two glyphs span more than half an advance apart");
    }
    fn seg_x(s: &PathSeg) -> Option<f32> {
        use PathSeg::*;
        match s { Move{x,..}|Line{x,..}|Quad{x,..}|Cubic{x,..} => Some(*x), Close => None }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use crate::layout::{anchor_fraction, justify_scale, fit_bbox, Anchor};
    #[test]
    fn anchor_fractions_are_ordered_top_to_bottom() {
        let f = test_font();
        let asc = anchor_fraction(&f, Anchor::Ascent);
        let cap = anchor_fraction(&f, Anchor::Cap);
        let mean = anchor_fraction(&f, Anchor::Meanline);
        let base = anchor_fraction(&f, Anchor::Baseline);
        let desc = anchor_fraction(&f, Anchor::Descent);
        assert!(asc == 0.0 && desc == 1.0);
        assert!(asc < cap && cap < mean && mean < base && base < desc); // monotonic down the em box
        assert!((anchor_fraction(&f, Anchor::Head) - 0.0).abs() < 1e-6);
        assert!((anchor_fraction(&f, Anchor::Center) - 0.5).abs() < 1e-6);
        assert!((anchor_fraction(&f, Anchor::Tail) - 1.0).abs() < 1e-6);
    }
    #[test]
    fn justify_scales_within_clamp() {
        assert!((justify_scale(500.0, 900.0, 0.72, 1.7) - 1.7).abs() < 1e-6); // wants 1.8, clamped to max
        assert!((justify_scale(1000.0, 900.0, 0.72, 1.7) - 0.9).abs() < 1e-6); // 0.9 within range
        assert!((justify_scale(2000.0, 900.0, 0.72, 1.7) - 0.72).abs() < 1e-6); // wants 0.45, clamped to min
    }
    #[test]
    fn fit_bbox_centers_and_scales() {
        // a 200x100 block into a 1080x1920 frame, pad 100
        let c = fit_bbox((0.0, 0.0, 200.0, 100.0), 1080.0, 1920.0, 100.0);
        // scale = min((1080-200)/200, (1920-200)/100) = min(4.4, 17.2) = 4.4
        assert!((c.scale - 4.4).abs() < 1e-3);
        assert!((c.cx - 100.0).abs() < 1e-3 && (c.cy - 50.0).abs() < 1e-3); // bbox center
    }
}
