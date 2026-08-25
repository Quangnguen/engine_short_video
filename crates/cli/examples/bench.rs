//! Standalone benchmark (not part of the `cli` binary): times `renderer::render_scene` alone,
//! no PNG encode, no ffmpeg — the number architecture doc §11 step 1 asks for ("worst-case
//! frame at 1080p on a real device"). Usage: `bench <font.ttf> [frames]`.

use std::path::PathBuf;
use std::time::Instant;

use cli::{demo_composition, load_default_fontset, lower_to_scene};
use renderer::render_scene;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let font_path = PathBuf::from(args.get(1).expect("usage: bench <font.ttf> [frames]"));
    let frames: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);

    let fonts = load_default_fontset(&font_path);
    println!("benchmark: demo composition, {frames} frames per size");
    for (width, height) in [(540, 960), (1080, 1920)] {
        let comp = demo_composition();
        let scene = lower_to_scene(&comp, &fonts, 30.0, width, height, "#000000");
        let mut worst_ms = 0.0f64;
        let started = Instant::now();
        let mut checksum = 0u8;
        for frame in 0..frames {
            let t = Instant::now();
            let pixmap = render_scene(&scene, frame as f32);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if ms > worst_ms { worst_ms = ms; }
            checksum ^= pixmap.data().iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
            std::hint::black_box(&pixmap);
        }
        let elapsed = started.elapsed().as_secs_f64();
        let avg_ms = elapsed * 1000.0 / frames as f64;
        let fps = frames as f64 / elapsed;
        println!("{width}x{height}: avg {avg_ms:.2} ms/frame, worst {worst_ms:.2} ms/frame, {fps:.2} fps, checksum {checksum:02x}");
    }
}
