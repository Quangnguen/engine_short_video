pub mod scene;
pub mod comp;

/// True iff the tree is fully lowered: no superset-only nodes remain, recursively.
pub fn is_lowered(n: &comp::CompNode) -> bool {
    use comp::CompNode::*;
    match n {
        Block(_) => false,
        Captions(_) => false, // superset-only: lowers to fit-box + glyph Paths
        Group(g) => g.children.iter().all(is_lowered),
        Leaf(node) => scene_node_is_lowered(node),
    }
}
fn scene_node_is_lowered(n: &scene::Node) -> bool {
    match n {
        scene::Node::Group { children, .. } => children.iter().all(scene_node_is_lowered),
        _ => true,
    }
}

#[cfg(test)]
mod comp_tests {
    use crate::comp::*;
    use crate::is_lowered;
    #[test]
    fn textblock_parses_and_is_not_lowered() {
        let j = r##"{"type":"textblock","justify":true,"blockWidth":900,"runs":[
            {"text":"NGOẠI TÌNH","sizeClass":"huge","fill":"#1AD67D",
             "anims":[{"target":"char","preset":"displace","origin":"center"},
                      {"target":"block","preset":"scaleOut","origin":"center"}]}]}"##;
        let n: CompNode = serde_json::from_str(j).unwrap();
        assert!(!is_lowered(&n)); // a TextBlock is superset-only
        match n { CompNode::Block(b) => {
            assert_eq!(b.runs.len(), 1);
            assert_eq!(b.runs[0].anims.len(), 2);
            assert!(matches!(b.runs[0].anims[0].target, AnimTarget::Char));
        }, _ => panic!() }
    }
    #[test]
    fn leaf_path_is_lowered() {
        let j = r##"{"type":"path","segs":[{"c":"move","x":0,"y":0}]}"##;
        let n: CompNode = serde_json::from_str(j).unwrap();
        assert!(is_lowered(&n));
    }
    #[test]
    fn group_of_leaves_is_lowered_iff_children_are() {
        let j = r##"{"children":[
            {"type":"path","segs":[{"c":"move","x":0,"y":0}]},
            {"type":"path","segs":[{"c":"move","x":1,"y":1}]}
        ]}"##;
        let n: CompNode = serde_json::from_str(j).unwrap();
        assert!(matches!(n, CompNode::Group(_)));
        assert!(is_lowered(&n));
    }
    #[test]
    fn group_containing_block_is_not_lowered() {
        let g = CompNode::Group(CompGroup {
            children: vec![CompNode::Block(Box::new(TextBlock {
                _t: TextBlockType::TextBlock,
                justify: false,
                block_width: 900.0,
                runs: vec![],
                camera: None,
            }))],
            ..Default::default()
        });
        assert!(!is_lowered(&g));
    }
}

#[cfg(test)]
mod tests {
    use crate::scene::*;
    #[test]
    fn parses_group_with_path_child() {
        let j = r##"{"fps":30,"width":1920,"height":1080,"bg":"#EDE7F6",
          "root":{"type":"group","transform":{"tx":960,"ty":940},
            "children":[{"type":"path","fill":{"paint":"solid","color":"#30B4FC"},
              "segs":[{"c":"move","x":0,"y":0},{"c":"line","x":20,"y":0}]}]}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        assert_eq!(s.bg, "#EDE7F6");
        match &s.root { Node::Group { children, .. } => assert_eq!(children.len(), 1), _ => panic!() }
    }
    #[test]
    fn scene_roundtrips_through_serialize() {
        let j = r##"{"fps":30,"width":1,"height":1,"bg":"#000","root":{"type":"group"}}"##;
        let s: Scene = serde_json::from_str(j).unwrap();
        assert_eq!(s.version, 1);
        let back = serde_json::to_string(&s).unwrap();
        let s2: Scene = serde_json::from_str(&back).unwrap();
        assert_eq!(s2.width, 1);
    }

    #[test]
    fn scene_validation_rejects_invalid_settings() {
        let invalid: Scene = serde_json::from_value(serde_json::json!({
            "version": 1,
            "fps": 0,
            "width": 0,
            "height": 1080,
            "bg": "#000000",
            "root": { "type": "group" }
        })).unwrap();

        assert_eq!(
            invalid.validate(),
            Err(SceneError::InvalidDimensions { width: 0, height: 1080 })
        );
    }

    #[test]
    fn scene_validation_rejects_unsupported_version() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "version": 2,
            "fps": 30,
            "width": 1920,
            "height": 1080,
            "bg": "#000000",
            "root": { "type": "group" }
        })).unwrap();

        assert_eq!(scene.validate(), Err(SceneError::UnsupportedVersion(2)));
    }
}
