//! `cli`: Composition -> lower -> render each frame -> PNG sequence -> ffmpeg -> mp4.
//!
//! Subcommands:
//!   cli render <composition.json> <font.ttf> <out.mp4> [--w 1080 --h 1920 --fps 30 --frames N]
//!   cli demo <font.ttf> <out.mp4>
//!   cli serve <font.ttf> [--port 7777 --out-dir ./engine-out]

use std::path::PathBuf;
use std::process::ExitCode;

use cli::{demo_composition, load_default_fontset, lower_to_scene, render_frame_to_png, render_scene_to_mp4};
use ir::comp::CompNode;
use renderer::render_scene;
use std::time::Instant;

const DEFAULT_W: u32 = 1080;
const DEFAULT_H: u32 = 1920;
const DEFAULT_FPS: u32 = 30;
const DEFAULT_FRAMES: usize = 60;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("render") => cmd_render(&args[2..]),
        Some("render-frame") => cmd_render_frame(&args[2..]),
        Some("bench") => cmd_bench(&args[2..]),
        Some("demo") => cmd_demo(&args[2..]),
        Some("serve") => cmd_serve(&args[2..]),
        _ => {
            eprintln!("usage:");
            eprintln!("  cli render <composition.json> <font.ttf> <out.mp4> [--w W --h H --fps FPS --frames N]");
            eprintln!("  cli render-frame <composition.json> <font.ttf> <out.png> [--frame FRAME --w W --h H --fps FPS]");
            eprintln!("  cli bench <font.ttf> [--frames N]");
            eprintln!("  cli demo <font.ttf> <out.mp4>");
            eprintln!("  cli serve <font.ttf> [--port 7777 --out-dir ./engine-out]");
            ExitCode::FAILURE
        }
    }
}

struct Opts {
    w: u32,
    h: u32,
    fps: u32,
    frames: usize,
}

/// Parse `--w`/`--h`/`--fps`/`--frames` flags out of the tail of the argv, in any order.
fn parse_opts(rest: &[String]) -> Opts {
    let mut o = Opts { w: DEFAULT_W, h: DEFAULT_H, fps: DEFAULT_FPS, frames: DEFAULT_FRAMES };
    let mut i = 0;
    while i < rest.len() {
        let val = |i: usize| rest.get(i + 1).unwrap_or_else(|| panic!("missing value for {}", rest[i]));
        match rest[i].as_str() {
            "--w" => { o.w = val(i).parse().expect("--w must be a number"); i += 2; }
            "--h" => { o.h = val(i).parse().expect("--h must be a number"); i += 2; }
            "--fps" => { o.fps = val(i).parse().expect("--fps must be a number"); i += 2; }
            "--frames" => { o.frames = val(i).parse().expect("--frames must be a number"); i += 2; }
            other => panic!("unknown flag {other}"),
        }
    }
    o
}

fn cmd_render(args: &[String]) -> ExitCode {
    if args.len() < 3 {
        eprintln!("usage: cli render <composition.json> <font.ttf> <out.mp4> [--w W --h H --fps FPS --frames N]");
        return ExitCode::FAILURE;
    }
    let comp_path = PathBuf::from(&args[0]);
    let font_path = PathBuf::from(&args[1]);
    let out_path = PathBuf::from(&args[2]);
    let opts = parse_opts(&args[3..]);

    let json = std::fs::read_to_string(&comp_path)
        .unwrap_or_else(|e| panic!("cli: failed to read {}: {e}", comp_path.display()));
    let comp: CompNode = serde_json::from_str(&json)
        .unwrap_or_else(|e| panic!("cli: failed to parse Composition JSON {}: {e}", comp_path.display()));

    let fonts = load_default_fontset(&font_path);
    // Lower ONCE: the Scene is parametric (Val/Expr fields), so re-lowering per frame would
    // be wasted work — render_scene(&scene, frame) alone drives the per-frame animation.
    let scene = lower_to_scene(&comp, &fonts, opts.fps as f32, opts.w, opts.h, "#000000");

    match render_scene_to_mp4(&scene, opts.frames, &out_path, opts.fps) {
        Ok(()) => {
            println!("wrote {} ({} frames @ {}fps, {}x{})", out_path.display(), opts.frames, opts.fps, opts.w, opts.h);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cli: render failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_render_frame(args: &[String]) -> ExitCode {
    if args.len() < 3 {
        eprintln!("usage: cli render-frame <composition.json> <font.ttf> <out.png> [--frame FRAME --w W --h H --fps FPS]");
        return ExitCode::FAILURE;
    }
    let comp_path = PathBuf::from(&args[0]);
    let font_path = PathBuf::from(&args[1]);
    let out_path = PathBuf::from(&args[2]);
    let mut frame = 0.0;
    let mut render_args = Vec::new();
    let mut i = 3;
    while i < args.len() {
        if args[i] == "--frame" {
            let value = args.get(i + 1).unwrap_or_else(|| panic!("missing value for --frame"));
            frame = value.parse().expect("--frame must be a number");
            i += 2;
        } else {
            render_args.push(args[i].clone());
            if let Some(value) = args.get(i + 1) {
                render_args.push(value.clone());
            }
            i += 2;
        }
    }
    let opts = parse_opts(&render_args);

    let json = std::fs::read_to_string(&comp_path)
        .unwrap_or_else(|e| panic!("cli: failed to read {}: {e}", comp_path.display()));
    let comp: CompNode = serde_json::from_str(&json)
        .unwrap_or_else(|e| panic!("cli: failed to parse Composition JSON {}: {e}", comp_path.display()));
    let fonts = load_default_fontset(&font_path);
    let scene = lower_to_scene(&comp, &fonts, opts.fps as f32, opts.w, opts.h, "#000000");

    match render_frame_to_png(&scene, frame, &out_path) {
        Ok(()) => {
            println!("wrote {} (frame {}, {}x{})", out_path.display(), frame, opts.w, opts.h);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cli: render-frame failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_bench(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("usage: cli bench <font.ttf> [--frames N]");
        return ExitCode::FAILURE;
    }
    let font_path = PathBuf::from(&args[0]);
    let opts = parse_opts(&args[1..]);
    let fonts = load_default_fontset(&font_path);
    let frames = opts.frames.max(1);

    println!("benchmark: demo render, {frames} frames per size");
    for (width, height) in [(540, 960), (1080, 1920)] {
        let comp = demo_composition();
        let scene = lower_to_scene(&comp, &fonts, DEFAULT_FPS as f32, width, height, "#000000");
        let started = Instant::now();
        let mut checksum = 0u8;
        for frame in 0..frames {
            let pixmap = render_scene(&scene, frame as f32);
            checksum ^= pixmap.data().iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
            std::hint::black_box(&pixmap);
        }
        let elapsed = started.elapsed().as_secs_f64();
        let ms_per_frame = elapsed * 1000.0 / frames as f64;
        let fps = frames as f64 / elapsed;
        println!("{width}x{height}: {ms_per_frame:.2} ms/frame, {fps:.2} fps, checksum {checksum:02x}");
    }
    ExitCode::SUCCESS
}

fn cmd_demo(args: &[String]) -> ExitCode {
    if args.len() < 2 {
        eprintln!("usage: cli demo <font.ttf> <out.mp4>");
        return ExitCode::FAILURE;
    }
    let font_path = PathBuf::from(&args[0]);
    let out_path = PathBuf::from(&args[1]);

    let fonts = load_default_fontset(&font_path);
    let comp = demo_composition();
    let scene = lower_to_scene(&comp, &fonts, DEFAULT_FPS as f32, DEFAULT_W, DEFAULT_H, "#000000");

    match render_scene_to_mp4(&scene, DEFAULT_FRAMES, &out_path, DEFAULT_FPS) {
        Ok(()) => {
            println!("wrote {} ({} frames @ {}fps, {}x{})", out_path.display(), DEFAULT_FRAMES, DEFAULT_FPS, DEFAULT_W, DEFAULT_H);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cli: demo failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_serve(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("usage: cli serve <font.ttf> [--port 7777 --out-dir ./engine-out]");
        return ExitCode::FAILURE;
    }
    let font_path = PathBuf::from(&args[0]);
    let mut port: u16 = 7777;
    let mut out_dir = PathBuf::from("./engine-out");
    let rest = &args[1..];
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--port" => { port = rest.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(port); i += 2; }
            "--out-dir" => { if let Some(d) = rest.get(i + 1) { out_dir = PathBuf::from(d); } i += 2; }
            other => { eprintln!("cli serve: unknown flag {other}"); return ExitCode::FAILURE; }
        }
    }
    match cli::serve::serve(&font_path, port, &out_dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("cli: serve failed: {e}"); ExitCode::FAILURE }
    }
}
