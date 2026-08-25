//! `cli serve`: a local render daemon. `POST /render` with a baked Composition renders an
//! mp4 to the out dir and returns its local path; `GET /health` for liveness.
//!
//! Deliberately minimal: a hand-rolled single-threaded HTTP/1.1 loop (Content-Length only,
//! no async runtime, no new deps). Renders are serial CPU work, so one connection at a time
//! is fine. This is the local-filesystem version of the design's fly.io render daemon — swap
//! the local write for an R2 upload later; the request/response contract stays the same.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use std::collections::HashMap;

use base64::Engine as _;
use ir::comp::CompNode;
use ir::scene::Scene;
use lower::FontSet;
use renderer::MediaMap;
use serde::Deserialize;
use tiny_skia::Pixmap;

use crate::{demo_composition, load_default_fontset, lower_to_scene, render_scene_to_mp4_media};

/// True if the bytes look like a decodable image (PNG or JPEG magic) vs. audio/other.
fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) || bytes.starts_with(&[0xFF, 0xD8])
}

/// Decode PNG/JPEG bytes → a tiny-skia `Pixmap` (the media-map value for `Node::Image`).
fn decode_image(bytes: &[u8]) -> Result<Pixmap, String> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Pixmap::decode_png(bytes).map_err(|e| format!("png: {e}"))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut dec = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        let px = dec.decode().map_err(|e| format!("jpeg: {e}"))?;
        let info = dec.info().ok_or("jpeg: no info")?;
        let (w, h) = (info.width as u32, info.height as u32);
        let mut pm = Pixmap::new(w, h).ok_or("jpeg: bad dims")?;
        let dst = pm.pixels_mut();
        match info.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => {
                for (i, p) in dst.iter_mut().enumerate() {
                    let (r, g, b) = (px[i * 3], px[i * 3 + 1], px[i * 3 + 2]);
                    *p = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, 255).unwrap();
                }
            }
            jpeg_decoder::PixelFormat::L8 => {
                for (i, p) in dst.iter_mut().enumerate() {
                    let v = px[i];
                    *p = tiny_skia::PremultipliedColorU8::from_rgba(v, v, v, 255).unwrap();
                }
            }
            other => return Err(format!("jpeg: unsupported pixel format {other:?}")),
        }
        Ok(pm)
    } else {
        Err("unrecognized image (not PNG/JPEG)".into())
    }
}

#[derive(Deserialize)]
struct RenderRequest {
    /// The baked Composition. Omit (or send `{}`) to render the built-in demo — handy for a smoke test.
    composition: Option<CompNode>,
    #[serde(default = "d_w")]
    w: u32,
    #[serde(default = "d_h")]
    h: u32,
    #[serde(default = "d_fps")]
    fps: u32,
    #[serde(default = "d_frames")]
    frames: usize,
    #[serde(default = "d_bg")]
    bg: String,
    /// Optional output filename (basename only; sanitized). Defaults to a timestamped name.
    out: Option<String>,
    /// Media for `Node::Image` uri lookups: uri → base64 PNG/JPEG (e.g. the card).
    #[serde(default)]
    media: HashMap<String, String>,
    /// A pre-baked Scene (composition → scene already lowered in WASM upstream). Takes precedence
    /// over `composition`, and needs NO font — all text is already glyph-outline Paths.
    #[serde(default)]
    scene: Option<Scene>,
    /// Audio timeline for the `composition` path (ignored when `scene` is sent directly — a
    /// pre-baked Scene already carries its own `audio`). Region `uri`s resolve from `media` like
    /// `Node::Image.uri`; non-image bytes in `media` are treated as audio source data.
    #[serde(default)]
    audio: Vec<ir::scene::AudioTrack>,
    /// EBU R128 integrated-loudness target for the mixed track (LUFS). Default -14.
    #[serde(default = "d_loudnorm")]
    loudnorm: f32,
    /// When true, include the finished mp4 as base64 in the response (so an off-box caller — the
    /// Workers API — can store it to R2 without filesystem access to the daemon).
    #[serde(default)]
    return_bytes: bool,
}
fn d_w() -> u32 { 1080 }
fn d_h() -> u32 { 1920 }
fn d_fps() -> u32 { 30 }
fn d_frames() -> usize { 60 }
fn d_bg() -> String { "#000000".to_string() }
fn d_loudnorm() -> f32 { -14.0 }

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Start the render daemon on `127.0.0.1:port`, writing mp4s under `out_dir`. Blocks forever.
pub fn serve(font_path: &Path, port: u16, out_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let fonts = load_default_fontset(font_path);
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!(
        "mintube engine serve → http://127.0.0.1:{port}  (out: {})",
        out_dir.display()
    );
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                if let Err(e) = handle(s, &fonts, out_dir) {
                    eprintln!("serve: connection error: {e}");
                }
            }
            Err(e) => eprintln!("serve: accept error: {e}"),
        }
    }
    Ok(())
}

fn handle(mut stream: TcpStream, fonts: &FontSet, out_dir: &Path) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);

    // request line: METHOD PATH HTTP/1.1
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    // headers → Content-Length
    let mut content_length = 0usize;
    loop {
        let mut h = String::new();
        let n = reader.read_line(&mut h)?;
        if n == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        let lower = h.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }

    // CORS: this daemon is meant to be called from the browser demo running on a different
    // origin (a different localhost port counts as cross-origin), so every response carries
    // an open Allow-Origin and preflight `OPTIONS` requests get an empty 204 to approve on.
    if method == "OPTIONS" {
        return respond_cors(&mut stream, 204, "No Content", "");
    }
    if method == "GET" && path == "/health" {
        return respond_cors(&mut stream, 200, "OK", r#"{"ok":true}"#);
    }
    if method == "POST" && path == "/render" {
        let mut body = vec![0u8; content_length];
        reader.read_exact(&mut body)?;
        match render_body(&body, fonts, out_dir) {
            Ok(json) => respond_cors(&mut stream, 200, "OK", &json),
            Err(e) => {
                let msg = e.to_string().replace('"', "'");
                respond_cors(&mut stream, 500, "Error", &format!(r#"{{"error":"{msg}"}}"#))
            }
        }
    } else {
        respond_cors(&mut stream, 404, "Not Found", r#"{"error":"not found"}"#)
    }
}

fn render_body(body: &[u8], fonts: &FontSet, out_dir: &Path) -> Res<String> {
    let req: RenderRequest = serde_json::from_slice(body)?;

    // resolve media by uri: image bytes → decoded Pixmap (for Node::Image); everything else →
    // raw bytes (audio regions read these). Same uri→media map, split by magic — audio is a
    // media input just like an image.
    let mut media = MediaMap::new();
    let mut audio_bytes: HashMap<String, Vec<u8>> = HashMap::new();
    for (uri, b64) in &req.media {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("media {uri}: base64 {e}"))?;
        if is_image(&bytes) {
            media.insert(uri.clone(), decode_image(&bytes).map_err(|e| format!("media {uri}: {e}"))?);
        } else {
            audio_bytes.insert(uri.clone(), bytes);
        }
    }

    // Scene: a pre-baked Scene (lowered in WASM upstream — no font needed) if provided, else
    // lower a Composition (or the demo) locally with the daemon's font. `req.audio` only applies
    // to the composition path — a pre-baked Scene already carries whatever audio it was baked with.
    let scene = if let Some(s) = req.scene {
        s
    } else {
        let comp: CompNode = req.composition.clone().unwrap_or_else(demo_composition);
        let mut scene = lower_to_scene(&comp, fonts, req.fps as f32, req.w, req.h, &req.bg);
        scene.audio = req.audio.clone();
        scene
    };

    let name = req
        .out
        .as_deref()
        .and_then(|s| Path::new(s).file_name().and_then(|f| f.to_str()).map(String::from))
        .unwrap_or_else(|| format!("render-{}.mp4", now_id()));
    let out_path: PathBuf = out_dir.join(name);

    let t = Instant::now();
    render_scene_to_mp4_media(&scene, req.frames, &out_path, req.fps, &media)?;
    // compile the scene's audio timeline (tracks → regions → effects) and mux over the video
    if !scene.audio.is_empty() {
        compile_audio_and_mux(&out_path, &scene.audio, &audio_bytes, req.loudnorm)?;
    }
    let ms = t.elapsed().as_millis();
    let path = out_path.display().to_string();
    let video_field = if req.return_bytes {
        let bytes = std::fs::read(&out_path)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        format!(r#","video":"{b64}""#)
    } else {
        String::new()
    };
    Ok(format!(
        r#"{{"path":"{path}","url":"file://{path}","frames":{},"durationMs":{ms}{video_field}}}"#,
        req.frames
    ))
}

/// Compile the scene's audio timeline (multi-track; each track = regions on a shared timeline +
/// per-track effects) into one ffmpeg `-filter_complex`, mix the tracks, EBU-normalize to
/// `loudnorm` LUFS, and mux over `video` in place (video stream copied). Region `uri`s are read
/// from `audio_bytes` (the media map). Unresolvable regions are skipped (logged).
fn compile_audio_and_mux(
    video: &Path,
    tracks: &[ir::scene::AudioTrack],
    audio_bytes: &HashMap<String, Vec<u8>>,
    loudnorm: f32,
) -> Res<()> {
    let mut tmp_files: Vec<PathBuf> = Vec::new();
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error"]);
    cmd.arg("-i").arg(video); // input 0 = the video

    let mut fc = String::new();
    let mut track_labels: Vec<String> = Vec::new();
    let mut input_idx = 1u32; // ffmpeg input index (0 is the video)

    for (ti, track) in tracks.iter().enumerate() {
        if track.mute || track.regions.is_empty() {
            continue;
        }
        let mut region_labels: Vec<String> = Vec::new();
        for (ri, region) in track.regions.iter().enumerate() {
            let Some(bytes) = audio_bytes.get(&region.uri) else {
                eprintln!("serve: audio region {}:{} uri {} not in media — skipping", ti, ri, region.uri);
                continue;
            };
            let ext = if bytes.starts_with(b"RIFF") { "wav" } else { "mp3" };
            let p = std::env::temp_dir().join(format!("mintube-aud-{}-{}-{}.{ext}", now_id(), ti, ri));
            std::fs::write(&p, bytes)?;
            // repeat = loop the source on input; `atrim` (below) bounds it to `duration`
            if region.repeat {
                cmd.args(["-stream_loop", "-1"]);
            }
            cmd.arg("-i").arg(&p);
            tmp_files.push(p);

            // per-region filter chain: trim (offset/duration) → reset pts → gain → delay to start
            let lbl = format!("r{ti}_{ri}");
            let mut chain = format!("[{input_idx}:a]");
            match (region.offset, region.duration) {
                (o, Some(d)) => chain.push_str(&format!("atrim=start={o}:duration={d},")),
                (o, None) if o > 0.0 => chain.push_str(&format!("atrim=start={o},")),
                _ => {}
            }
            chain.push_str("asetpts=PTS-STARTPTS,");
            if region.gain != 1.0 {
                chain.push_str(&format!("volume={},", region.gain));
            }
            let start_ms = (region.start * 1000.0).round() as i64;
            if start_ms > 0 {
                chain.push_str(&format!("adelay={start_ms}:all=1,"));
            }
            chain.push_str("aresample=48000");
            chain.push_str(&format!("[{lbl}];"));
            fc.push_str(&chain);
            region_labels.push(lbl);
            input_idx += 1;
        }
        if region_labels.is_empty() {
            continue;
        }
        // sum this track's regions → apply track gain + effects → track label
        let track_lbl = format!("t{ti}");
        if region_labels.len() == 1 {
            fc.push_str(&format!("[{}]anull[{track_lbl}_m];", region_labels[0]));
        } else {
            for l in &region_labels {
                fc.push_str(&format!("[{l}]"));
            }
            fc.push_str(&format!("amix=inputs={}:normalize=0[{track_lbl}_m];", region_labels.len()));
        }
        // track gain + per-track effects (fade | lowpass | highpass; duck is a follow-up)
        let mut post = format!("[{track_lbl}_m]");
        if track.gain != 1.0 {
            post.push_str(&format!("volume={},", track.gain));
        }
        for eff in &track.effects {
            match eff.kind.as_str() {
                "fade" => {
                    let fin = eff.params.get("in").copied().unwrap_or(0.0);
                    let fout = eff.params.get("out").copied().unwrap_or(0.0);
                    if fin > 0.0 {
                        post.push_str(&format!("afade=t=in:st=0:d={fin},"));
                    }
                    if fout > 0.0 {
                        // fade out relative to end needs a known length; approximate from region span
                        let end = track
                            .regions
                            .iter()
                            .map(|r| r.start + r.duration.unwrap_or(0.0))
                            .fold(0.0f32, f32::max);
                        let st = (end - fout).max(0.0);
                        post.push_str(&format!("afade=t=out:st={st}:d={fout},"));
                    }
                }
                "lowpass" => {
                    let f = eff.params.get("freq").copied().unwrap_or(3000.0);
                    post.push_str(&format!("lowpass=f={f},"));
                }
                "highpass" => {
                    let f = eff.params.get("freq").copied().unwrap_or(200.0);
                    post.push_str(&format!("highpass=f={f},"));
                }
                other => eprintln!("serve: unknown audio effect '{other}' on track {ti} — ignoring"),
            }
        }
        post.push_str("aresample=48000");
        post.push_str(&format!("[{track_lbl}];"));
        fc.push_str(&post);
        track_labels.push(track_lbl);
    }

    if track_labels.is_empty() {
        return Ok(()); // nothing resolved — leave the video-only render
    }
    for l in &track_labels {
        fc.push_str(&format!("[{l}]"));
    }
    fc.push_str(&format!(
        "amix=inputs={}:normalize=0:dropout_transition=0,loudnorm=I={}:TP=-1.5:LRA=11[aout]",
        track_labels.len(),
        loudnorm
    ));

    let muxed = video.with_extension("muxed.mp4");
    let status = cmd
        .args(["-filter_complex", &fc])
        .args(["-map", "0:v", "-map", "[aout]", "-c:v", "copy", "-c:a", "aac", "-shortest"])
        .arg(&muxed)
        .status()?;
    for p in &tmp_files {
        let _ = std::fs::remove_file(p);
    }
    if !status.success() {
        return Err(format!("ffmpeg audio compile/mux exited with {status}").into());
    }
    std::fs::rename(&muxed, video)?;
    Ok(())
}

fn now_id() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Write an HTTP response, with the CORS headers a cross-origin browser `fetch` (the web demo,
/// on a different localhost port) needs both on the real response and its preflight `OPTIONS`.
fn respond_cors(stream: &mut TcpStream, code: u16, reason: &str, body: &str) -> std::io::Result<()> {
    let res = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\n\r\n{body}",
        body.as_bytes().len()
    );
    stream.write_all(res.as_bytes())?;
    stream.flush()
}
