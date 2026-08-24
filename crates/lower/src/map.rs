//! Leaf-level mappings from typography/Composition primitives to Scene primitives:
//! glyph `Contour` -> `ir::scene::Seg`, `sizeClass` -> px, and a color string -> `ir::scene::Fill`.

use expr::Val;
use ir::scene::{ColorVal, Fill, Seg};
use typography::outline::{Contour, PathSeg};

/// Fixed sizeClass -> px map (spec §3): small/med/big/huge.
pub fn size_class_px(size_class: &str) -> f32 {
    match size_class {
        "small" => 52.0,
        "med" | "medium" => 82.0,
        "big" => 122.0,
        "huge" => 178.0,
        other => panic!("unknown sizeClass {other:?} (expected small|med|big|huge)"),
    }
}

/// A plain color string (e.g. `"#1AD67D"`) -> a solid `Fill`.
pub fn color_fill(color: &str) -> Fill {
    Fill::Solid { color: ColorVal::Static(color.to_string()) }
}

fn seg_from_pathseg(p: &PathSeg) -> Seg {
    match *p {
        PathSeg::Move { x, y } => Seg::Move { x: Val::Num(x), y: Val::Num(y) },
        PathSeg::Line { x, y } => Seg::Line { x: Val::Num(x), y: Val::Num(y) },
        PathSeg::Quad { cx, cy, x, y } => {
            Seg::Quad { cx: Val::Num(cx), cy: Val::Num(cy), x: Val::Num(x), y: Val::Num(y) }
        }
        PathSeg::Cubic { c1x, c1y, c2x, c2y, x, y } => Seg::Cubic {
            c1x: Val::Num(c1x),
            c1y: Val::Num(c1y),
            c2x: Val::Num(c2x),
            c2y: Val::Num(c2y),
            x: Val::Num(x),
            y: Val::Num(y),
        },
        PathSeg::Close => Seg::Close,
    }
}

/// Map one outlined glyph `Contour` to a Scene `Seg` list (a single Path's `segs`).
pub fn contour_to_segs(c: &Contour) -> Vec<Seg> {
    c.segs.iter().map(seg_from_pathseg).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_classes_map_to_fixed_px() {
        assert_eq!(size_class_px("small"), 52.0);
        assert_eq!(size_class_px("med"), 82.0);
        assert_eq!(size_class_px("big"), 122.0);
        assert_eq!(size_class_px("huge"), 178.0);
    }

    #[test]
    fn contour_move_line_close_maps_segs_in_order() {
        let c = Contour {
            segs: vec![
                PathSeg::Move { x: 0.0, y: 0.0 },
                PathSeg::Line { x: 10.0, y: 0.0 },
                PathSeg::Close,
            ],
        };
        let segs = contour_to_segs(&c);
        assert_eq!(segs.len(), 3);
        assert!(matches!(segs[0], Seg::Move { .. }));
        assert!(matches!(segs[1], Seg::Line { .. }));
        assert!(matches!(segs[2], Seg::Close));
    }
}
