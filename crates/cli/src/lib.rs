//! `cli`: the engine's shippable artifact — Composition JSON (or a Rust-built demo) ->
//! `lower` (once) -> `render_scene` (per frame) -> PNG sequence -> `ffmpeg` -> mp4.
//!
//! This crate is the one place in the workspace allowed to touch `std::fs`/`std::process`
//! (the WASM-safe path is `lower`/`renderer`/`typography`, which never touch either).

use std::path::Path;
use std::process::Command;

use ir::comp::{Anim, AnimTarget, CompNode, TextBlock, TextBlockType, TextRun};
use ir::scene::{Node, Scene};
use lower::FontSet;
use renderer::{render_scene, render_scene_with_media, MediaMap};
use typography::font::Font;

pub mod serve;

/// Load a single TTF/OTF font from disk into a `FontSet` keyed `"default"` (the key
/// `lower::text::pick_font` falls back to when no run names a font explicitly).
pub fn load_default_fontset(font_path: &Path) -> FontSet {
    let bytes = std::fs::read(font_path)
        .unwrap_or_else(|e| panic!("cli: failed to read font {}: {e}", font_path.display()));
    let font = Font::load(&bytes)
        .unwrap_or_else(|| panic!("cli: failed to parse font {}", font_path.display()));
    let mut fonts = FontSet::new();
    fonts.insert("default".to_string(), font);
    fonts
}

/// Lower a `CompNode` into a render-ready `Scene`, ONCE (lowering is frame-independent —
/// it produces a parametric Scene whose `Val`/`Expr` fields are evaluated per frame by
/// `render_scene`). Never re-lower inside a per-frame loop.
pub fn lower_to_scene(comp: &CompNode, fonts: &FontSet, fps: f32, width: u32, height: u32, bg: &str) -> Scene {
    let root: Node = lower::lower(comp, fonts, fps, width as f32, height as f32);
    Scene { version: 1, fps, width, height, bg: bg.to_string(), root, audio: vec![], visual: vec![] }
}

/// Render `n_frames` frames of `scene` (frame 0..n_frames) to `dir/f%04d.png`. Returns the
/// number of files written. Deterministic (same scene+frame -> byte-identical PNG).
pub fn render_frames_to_dir(scene: &Scene, n_frames: usize, dir: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(dir)?;
    for f in 0..n_frames {
        let pm = render_scene(scene, f as f32);
        let path = dir.join(format!("f{f:04}.png"));
        pm.save_png(&path).map_err(|e| std::io::Error::other(format!("save_png: {e}")))?;
    }
    Ok(n_frames)
}

/// Render one frame of `scene` to a PNG file. Validates the scene before allocating the pixmap.
pub fn render_frame_to_png(scene: &Scene, frame: f32, out_path: &Path) -> std::io::Result<()> {
    scene.validate().map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let pm = render_scene(scene, frame);
    pm.save_png(out_path).map_err(|e| std::io::Error::other(format!("save_png: {e}")))
}

/// Encode a `f%04d.png` sequence in `frames_dir` into an H.264/yuv420p mp4 at `out_path`,
/// via a plain `ffmpeg` subprocess invocation (image2 demuxer -> libx264). Requires `ffmpeg`
/// on PATH; returns an error (not a panic) if the binary is missing or exits non-zero, so
/// callers (and tests) can gate on availability instead of hard-failing.
pub fn encode_mp4(frames_dir: &Path, out_path: &Path, fps: u32) -> std::io::Result<()> {
    let pattern = frames_dir.join("f%04d.png");
    let status = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-framerate"])
        .arg(fps.to_string())
        .args(["-i"])
        .arg(&pattern)
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(out_path)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(format!("ffmpeg exited with {status}")));
    }
    Ok(())
}

/// Render `comp` (already lowered to `scene`) for `n_frames` frames -> temp PNG dir ->
/// `ffmpeg` -> `out_path`, then clean up the temp frames. The end-to-end "frames -> mp4"
/// half of the pipeline, reused by both the `render` and `demo` subcommands.
pub fn render_scene_to_mp4(scene: &Scene, n_frames: usize, out_path: &Path, fps: u32) -> std::io::Result<()> {
    render_scene_to_mp4_media(scene, n_frames, out_path, fps, &MediaMap::new())
}

/// Like `render_scene_to_mp4`, but with a resolved `MediaMap` for `Node::Image` uri lookups
/// (the daemon decodes card/media bytes and passes them here).
pub fn render_scene_to_mp4_media(
    scene: &Scene,
    n_frames: usize,
    out_path: &Path,
    fps: u32,
    media: &MediaMap,
) -> std::io::Result<()> {
    let tmp = std::env::temp_dir().join(format!("mintube-cli-frames-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    for f in 0..n_frames {
        let pm = render_scene_with_media(scene, f as f32, media);
        pm.save_png(&tmp.join(format!("f{f:04}.png")))
            .map_err(|e| std::io::Error::other(format!("save_png: {e}")))?;
    }
    let result = encode_mp4(&tmp, out_path, fps);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Build the demo Composition: a `TextBlock` for the VN hook "Tôi phát hiện" — three runs
/// mixing `sizeClass`, a `fadeUp` word-target anim with a small per-word stagger, ~2s @ 30fps
/// (see `ENTRANCE_DUR_SEC` in `lower::anim` for the per-word entrance length).
pub fn demo_composition() -> CompNode {
    let word_fade_up = |stagger: f32| Anim {
        target: AnimTarget::Word,
        preset: "fadeUp".to_string(),
        origin: "baseline".to_string(),
        stagger: Some(stagger),
    };
    CompNode::Block(Box::new(TextBlock {
        _t: TextBlockType::TextBlock,
        justify: false,
        block_width: 900.0,
        camera: None,
        runs: vec![
            TextRun { text: "Tôi".to_string(), size_class: "med".to_string(), fill: Some("#FFFFFF".to_string()), anims: vec![word_fade_up(6.0)], t_in: 0.0 },
            TextRun { text: "phát".to_string(), size_class: "big".to_string(), fill: Some("#FFD23F".to_string()), anims: vec![word_fade_up(6.0)], t_in: 0.0 },
            TextRun { text: "hiện".to_string(), size_class: "huge".to_string(), fill: Some("#1AD67D".to_string()), anims: vec![word_fade_up(6.0)], t_in: 0.0 },
        ],
    }))
    // (glow is available: wrap this Block in a CompNode::Group{isolate:true,
    //  effects:[Effect{kind:"glow", ...}]} — kept off the default demo so it stays fast in debug)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 1080;
    const H: u32 = 1920;
    const FPS: f32 = 30.0;

    fn demo_font_bytes() -> Vec<u8> {
        // A real, small, embeddable TTF for tests: reuse whatever test font the workspace
        // already ships for typography/lower tests.
        let candidates = ["../typography/assets/BeVietnamPro-Regular.ttf"];
        for c in candidates {
            if let Ok(b) = std::fs::read(c) {
                return b;
            }
        }
        panic!("cli tests: no test font fixture found; checked {candidates:?}");
    }

    fn demo_scene() -> Scene {
        let mut fonts = FontSet::new();
        fonts.insert("default".to_string(), Font::load(&demo_font_bytes()).expect("parse test font"));
        let comp = demo_composition();
        lower_to_scene(&comp, &fonts, FPS, W, H, "#000000")
    }

    #[test]
    fn demo_composition_lowers_once_and_animates_between_frame_0_and_a_late_frame() {
        let scene = demo_scene();

        let early = render_scene(&scene, 0.0);
        let late = render_scene(&scene, 45.0); // ~1.5s in, well past the fade-up entrance

        assert_ne!(early.data(), late.data(), "expected motion: frame 0 and frame 45 should differ");

        let mut dark_px = 0usize;
        for px in late.pixels() {
            // bg is #000000; any run's fill (#FFFFFF/#FFD23F/#1AD67D) reads as non-black ink.
            if px.red() as u32 + px.green() as u32 + px.blue() as u32 > 60 {
                dark_px += 1;
            }
        }
        assert!(dark_px > 100, "expected glyph ink on the late frame, got {dark_px} lit px");
    }

    #[test]
    fn render_frames_to_dir_writes_one_png_per_frame() {
        let scene = demo_scene();
        let dir = std::env::temp_dir().join(format!("mintube-cli-test-frames-{}", std::process::id()));
        let n = render_frames_to_dir(&scene, 5, &dir).expect("render frames");
        assert_eq!(n, 5);

        let files: Vec<_> = std::fs::read_dir(&dir).expect("read dir").collect();
        assert_eq!(files.len(), 5, "expected exactly 5 PNG files");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.metadata().unwrap().len() > 0, "PNG file should be nonzero size");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_frame_to_png_writes_a_nonempty_png() {
        let scene = demo_scene();
        let out = std::env::temp_dir().join(format!("mintube-cli-test-frame-{}.png", std::process::id()));

        render_frame_to_png(&scene, 15.0, &out).expect("render frame");

        let bytes = std::fs::read(&out).expect("read PNG");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(!bytes.is_empty());
        let _ = std::fs::remove_file(&out);
    }

    fn ffmpeg_available() -> bool {
        Command::new("ffmpeg").arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
    }
    fn ffprobe_available() -> bool {
        Command::new("ffprobe").arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
    }

    #[test]
    fn demo_end_to_end_to_mp4_when_ffmpeg_is_on_path() {
        if !ffmpeg_available() {
            eprintln!("skipping: ffmpeg not on PATH");
            return;
        }
        let scene = demo_scene();
        let out = std::env::temp_dir().join(format!("mintube-cli-test-{}.mp4", std::process::id()));
        render_scene_to_mp4(&scene, 60, &out, 30).expect("render_scene_to_mp4");

        let meta = std::fs::metadata(&out).expect("mp4 should exist");
        assert!(meta.len() > 0, "mp4 should be nonzero size");

        if ffprobe_available() {
            let output = Command::new("ffprobe")
                .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
                .arg(&out)
                .output()
                .expect("run ffprobe");
            let count: i64 = String::from_utf8_lossy(&output.stdout).trim().parse().unwrap_or(-1);
            assert_eq!(count, 60, "expected 60 encoded frames");
        }

        let _ = std::fs::remove_file(&out);
    }
}
