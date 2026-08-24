//! `lower`: Composition tree -> Scene tree. WASM-safe (no fs/env/FFI); fonts are
//! passed in pre-loaded by the caller (see `FontSet`).

pub mod anim;
pub mod captions;
pub mod map;
pub mod text;

use std::collections::BTreeMap;

use ir::comp::CompNode;
use ir::scene::Node;
use typography::font::Font;

/// name -> loaded font. Loaded by the caller (cli/wasm host); `lower` never touches fs/env.
pub type FontSet = BTreeMap<String, Font>;

/// Lower a Composition node into a render-ready Scene node.
///
/// `frame_w`/`frame_h` are the output frame dimensions (needed to fit the camera for
/// `CompNode::Block`'s text pipeline) — not present in the abridged spec signature,
/// added here since `typography::fit_bbox` requires them and nothing else in the
/// Composition tree currently carries frame size.
pub fn lower(comp: &CompNode, fonts: &FontSet, fps: f32, frame_w: f32, frame_h: f32) -> Node {
    match comp {
        CompNode::Leaf(node) => (**node).clone(),
        CompNode::Group(g) => Node::Group {
            transform: g.transform.clone(),
            opacity: expr::v1(),
            clip: None,
            blend: g.blend.clone(),
            isolate: g.isolate,
            effects: g.effects.clone(),
            children: g.children.iter().map(|c| lower(c, fonts, fps, frame_w, frame_h)).collect(),
            id: None,
        },
        CompNode::Block(tb) => text::lower_text_block(tb, fonts, fps, frame_w, frame_h),
        CompNode::Captions(cap) => {
            let font = fonts.get("default").or_else(|| fonts.values().next()).expect("lower: FontSet empty");
            Node::Group {
                transform: None,
                opacity: expr::v1(),
                clip: None,
                blend: None,
                isolate: false,
                effects: vec![],
                children: captions::lower_captions(cap, font, frame_w, frame_h, fps),
                id: Some("captions".to_string()),
            }
        }
    }
}

/// Build the visual timeline lanes from a composition's top-level structure — metadata for editors
/// (`root` stays the render source). Each top-level child → a lane; a `Captions` child → one region
/// per phrase chunk (labelled with its text); other children → one full-length region.
pub fn build_visual_tracks(comp: &CompNode, total_sec: f32) -> Vec<ir::scene::VisualTrack> {
    use ir::scene::{Node, VisualRegion, VisualTrack};
    let children: Vec<&CompNode> = match comp {
        CompNode::Group(g) => g.children.iter().collect(),
        other => vec![other],
    };
    let full = |label: &str| vec![VisualRegion { start: 0.0, duration: Some(total_sec.max(0.0)), label: Some(label.to_string()) }];
    children
        .iter()
        .enumerate()
        .map(|(i, child)| {
            let (id, regions) = match child {
                CompNode::Captions(cap) => (
                    "captions".to_string(),
                    captions::caption_chunks(cap)
                        .into_iter()
                        .map(|(s, e, t)| VisualRegion { start: s, duration: Some((e - s).max(0.0)), label: Some(t) })
                        .collect(),
                ),
                CompNode::Leaf(node) => match &**node {
                    Node::Image { uri, .. } => (uri.clone(), full(uri)),
                    _ => ("layer".to_string(), full("layer")),
                },
                CompNode::Block(_) => ("text".to_string(), full("text")),
                CompNode::Group(_) => ("group".to_string(), full("group")),
            };
            VisualTrack { id: Some(id), order: i as i32, regions }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use expr::Val;
    use ir::comp::CompGroup;

    fn leaf_rect(x: f32) -> CompNode {
        CompNode::Leaf(Box::new(Node::Rect {
            x: Val::Num(x),
            y: Val::Num(0.0),
            w: Val::Num(10.0),
            h: Val::Num(10.0),
            r: None,
            fill: None,
            stroke: None,
            opacity: expr::v1(),
            transform: None,
        }))
    }

    #[test]
    fn group_of_two_leaf_rects_lowers_to_scene_group_with_two_rect_children() {
        let comp = CompNode::Group(CompGroup { children: vec![leaf_rect(0.0), leaf_rect(20.0)], ..Default::default() });
        let fonts = FontSet::new();
        let out = lower(&comp, &fonts, 30.0, 1080.0, 1920.0);

        match &out {
            Node::Group { children, .. } => {
                assert_eq!(children.len(), 2);
                assert!(children.iter().all(|c| matches!(c, Node::Rect { .. })));
            }
            _ => panic!("expected a Scene::Group"),
        }
        assert!(ir::is_lowered(&CompNode::Leaf(Box::new(out))));
    }
}
