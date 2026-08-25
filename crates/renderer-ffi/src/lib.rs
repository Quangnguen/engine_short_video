//! `renderer-ffi`: the plain C ABI seam architecture doc §5 calls for — the per-frame
//! pixel-pumping hot path a native `<RendererPreview />` view or `renderToFile` loop calls
//! directly, bypassing UniFFI marshaling (which is fine for the infrequent Scene API, but
//! wasteful at 30-60 calls/sec). Scenes are wired by id (`Mutex<HashMap<u64, Scene>>`), not by
//! handle — smuggling a Rust reference across the FFI boundary into Swift/Kotlin is an
//! unnecessary fight (§5 "Wire scenes by id, not handle").
//!
//! `renderer_frame` takes `stride`/`fmt` even though `tiny-skia`/`render_scene` support
//! neither: it renders into a tight internal buffer, then does one swizzle+stride-fixup pass
//! into the caller's buffer — `ANativeWindow_lock` hands back a padded stride regardless, and
//! iOS wants BGRA. This keeps both platform callers trivial.

use std::collections::HashMap;
use std::slice;
use std::sync::{Mutex, OnceLock};

use ir::comp::CompNode;
use ir::scene::Scene;
use renderer::MediaMap;

const FORMAT_RGBA: u32 = 0;
const FORMAT_BGRA: u32 = 1;

const OK: i32 = 0;
const ERR_INVALID_ARGUMENT: i32 = -1;
const ERR_UNKNOWN_SCENE: i32 = -2;
const ERR_SIZE_MISMATCH: i32 = -3;
const ERR_BUFFER: i32 = -4;
const ERR_LOCK: i32 = -6;

/// A scene plus whatever media (images, by uri) it references. Media is attached after
/// creation via `renderer_set_image` — an `Image` node with no matching uri is a silent no-op,
/// same as `renderer::render_scene_with_media` already does for the web/cli paths.
struct SceneEntry {
    scene: Scene,
    media: MediaMap,
}

struct Registry {
    next_id: u64,
    scenes: HashMap<u64, SceneEntry>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry { next_id: 1, scenes: HashMap::new() }))
}

fn insert_scene(registry: &mut Registry, scene: Scene) -> u64 {
    let id = registry.next_id;
    registry.next_id = registry.next_id.wrapping_add(1).max(1);
    registry.scenes.insert(id, SceneEntry { scene, media: MediaMap::new() });
    id
}

/// Parse and store a Scene JSON document, returning its process-local id.
/// Returns 0 when the input is null, invalid UTF-8/JSON, or doesn't match the `Scene` shape.
#[no_mangle]
pub unsafe extern "C" fn renderer_scene_create(json_ptr: *const u8, json_len: usize) -> u64 {
    if json_ptr.is_null() || json_len == 0 {
        return 0;
    }
    let bytes = slice::from_raw_parts(json_ptr, json_len);
    let scene: Scene = match serde_json::from_slice(bytes) {
        Ok(scene) => scene,
        Err(_) => return 0,
    };

    let mut registry = match registry().lock() {
        Ok(registry) => registry,
        Err(_) => return 0,
    };
    insert_scene(&mut registry, scene)
}

/// Parse a Composition JSON document (not a Scene — `TextBlock`/`Captions`/`Group` etc., the
/// authored document), lower it with `font_bytes` as the `"default"` font, and store the
/// resulting Scene. This is the on-device counterpart of `engine-wasm::bake()` — same
/// `lower::lower` call, just reached from Kotlin/JNI instead of JS. Returns 0 on any failure
/// (bad JSON, bad font, empty inputs).
#[no_mangle]
pub unsafe extern "C" fn renderer_scene_create_from_composition(
    comp_json_ptr: *const u8,
    comp_json_len: usize,
    font_bytes_ptr: *const u8,
    font_bytes_len: usize,
    w: u32,
    h: u32,
    fps: f32,
    bg_ptr: *const u8,
    bg_len: usize,
) -> u64 {
    if comp_json_ptr.is_null() || comp_json_len == 0 || font_bytes_ptr.is_null() || font_bytes_len == 0 || w == 0 || h == 0 {
        return 0;
    }
    let comp_bytes = slice::from_raw_parts(comp_json_ptr, comp_json_len);
    let comp: CompNode = match serde_json::from_slice(comp_bytes) {
        Ok(comp) => comp,
        Err(_) => return 0,
    };
    let bg = if bg_ptr.is_null() || bg_len == 0 {
        "#000000".to_string()
    } else {
        match std::str::from_utf8(slice::from_raw_parts(bg_ptr, bg_len)) {
            Ok(s) => s.to_string(),
            Err(_) => return 0,
        }
    };

    let font_bytes = slice::from_raw_parts(font_bytes_ptr, font_bytes_len);
    let Some(font) = typography::font::Font::load(font_bytes) else { return 0 };
    let mut fonts = lower::FontSet::new();
    fonts.insert("default".to_string(), font);

    let root = lower::lower(&comp, &fonts, fps, w as f32, h as f32);
    let scene = Scene { fps, width: w, height: h, bg, root, audio: vec![], visual: vec![] };

    let mut registry = match registry().lock() {
        Ok(registry) => registry,
        Err(_) => return 0,
    };
    insert_scene(&mut registry, scene)
}

/// Decode PNG/JPEG `bytes` and register them under `uri` for `scene_id`'s `Node::Image`
/// lookups. Mirrors `engine-wasm`'s `decode_image_bytes`/`set_image` — duplicated rather than
/// shared since the two crates target different platforms.
#[no_mangle]
pub unsafe extern "C" fn renderer_set_image(
    scene_id: u64,
    uri_ptr: *const u8,
    uri_len: usize,
    bytes_ptr: *const u8,
    bytes_len: usize,
) -> i32 {
    if scene_id == 0 || uri_ptr.is_null() || uri_len == 0 || bytes_ptr.is_null() || bytes_len == 0 {
        return ERR_INVALID_ARGUMENT;
    }
    let uri = match std::str::from_utf8(slice::from_raw_parts(uri_ptr, uri_len)) {
        Ok(s) => s.to_string(),
        Err(_) => return ERR_INVALID_ARGUMENT,
    };
    let bytes = slice::from_raw_parts(bytes_ptr, bytes_len);
    let pixmap = match decode_image_bytes(bytes) {
        Ok(pixmap) => pixmap,
        Err(_) => return ERR_INVALID_ARGUMENT,
    };

    let mut registry = match registry().lock() {
        Ok(registry) => registry,
        Err(_) => return ERR_LOCK,
    };
    let Some(entry) = registry.scenes.get_mut(&scene_id) else {
        return ERR_UNKNOWN_SCENE;
    };
    entry.media.insert(uri, pixmap);
    OK
}

/// Decode PNG/JPEG bytes (sniffed by magic number) into a `Pixmap`. Mirrors
/// `cli::serve::decode_image` / `engine-wasm::decode_image_bytes`.
fn decode_image_bytes(bytes: &[u8]) -> Result<tiny_skia::Pixmap, String> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        tiny_skia::Pixmap::decode_png(bytes).map_err(|e| format!("png: {e}"))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut dec = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        let px = dec.decode().map_err(|e| format!("jpeg: {e}"))?;
        let info = dec.info().ok_or("jpeg: no info")?;
        let (w, h) = (info.width as u32, info.height as u32);
        let mut pm = tiny_skia::Pixmap::new(w, h).ok_or("jpeg: bad dims")?;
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

/// Destroy a previously created scene. Unknown ids are ignored.
#[no_mangle]
pub extern "C" fn renderer_scene_destroy(scene_id: u64) {
    if let Ok(mut registry) = registry().lock() {
        registry.scenes.remove(&scene_id);
    }
}

/// Render one frame into a caller-owned strided RGBA or BGRA buffer.
///
/// `time_ms` is converted to the Scene's frame coordinate using its fps. `fmt` is 0 for RGBA,
/// 1 for BGRA. Returns 0 on success and a negative error code otherwise. No un-premultiply
/// step: frame backgrounds are opaque (mp4 has no alpha), so premultiplied == straight here —
/// unlike the browser canvas path (`engine-wasm::Engine::render`), which un-premultiplies
/// because `ImageData` composites over a possibly-transparent page.
#[no_mangle]
pub unsafe extern "C" fn renderer_frame(
    scene_id: u64,
    time_ms: u32,
    ptr: *mut u8,
    w: u32,
    h: u32,
    stride: u32,
    fmt: u32,
) -> i32 {
    if scene_id == 0 || ptr.is_null() || w == 0 || h == 0 || stride < w.saturating_mul(4) {
        return ERR_INVALID_ARGUMENT;
    }
    if fmt != FORMAT_RGBA && fmt != FORMAT_BGRA {
        return ERR_INVALID_ARGUMENT;
    }

    let registry_guard = match registry().lock() {
        Ok(registry) => registry,
        Err(_) => return ERR_LOCK,
    };
    let entry = match registry_guard.scenes.get(&scene_id) {
        Some(entry) => entry,
        None => return ERR_UNKNOWN_SCENE,
    };
    if entry.scene.width != w || entry.scene.height != h {
        return ERR_SIZE_MISMATCH;
    }

    let frame = time_ms as f32 * entry.scene.fps / 1000.0;
    let pixmap = renderer::render_scene_with_media(&entry.scene, frame, &entry.media);
    let tight = pixmap.data(); // premultiplied RGBA8, tightly packed (stride == w*4)

    let stride = stride as usize;
    let row_bytes = w as usize * 4;
    let output_len = match stride.checked_mul(h as usize) {
        Some(size) => size,
        None => return ERR_BUFFER,
    };
    let output = slice::from_raw_parts_mut(ptr, output_len);
    for (source, destination) in tight.chunks_exact(row_bytes).zip(output.chunks_exact_mut(stride)) {
        if fmt == FORMAT_RGBA {
            destination[..row_bytes].copy_from_slice(source);
        } else {
            for (source_pixel, destination_pixel) in source.chunks_exact(4).zip(destination[..row_bytes].chunks_exact_mut(4)) {
                destination_pixel.copy_from_slice(&[source_pixel[2], source_pixel[1], source_pixel[0], source_pixel[3]]);
            }
        }
        destination[row_bytes..].fill(0);
    }
    OK
}

/// JNI-naming-convention wrappers around the plain C ABI above, so `expo.modules.mintuberenderer
/// .RustBridge`'s `external fun` declarations resolve without a separate C++/CMake bridge.
/// `RustBridge` is a single Kotlin `object` shared by both the Expo Module (infrequent calls:
/// createScene/destroyScene) and the native View's own per-frame draw loop (renderFrame) — one
/// `loadLibrary` + one set of JNI symbols either caller can use, instead of duplicating the
/// binding per Kotlin class. Mangled names encode the Kotlin package+class exactly (dots ->
/// underscores; a literal underscore in a real identifier would need `_1` escaping, but none of
/// these names have one) — rename `RustBridge` or move package and these must be renamed to match.
#[cfg(target_os = "android")]
mod android {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use jni::objects::{JByteArray, JClass, JObject, JString};
    use jni::sys::{jfloat, jint, jlong};
    use jni::JNIEnv;
    use ndk::hardware_buffer_format::HardwareBufferFormat;
    use ndk::native_window::NativeWindow;

    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererSceneCreate<'local>(
        env: JNIEnv<'local>,
        _class: JClass<'local>,
        json: JByteArray<'local>,
    ) -> jlong {
        let bytes = match env.convert_byte_array(&json) {
            Ok(bytes) => bytes,
            Err(_) => return 0,
        };
        unsafe { super::renderer_scene_create(bytes.as_ptr(), bytes.len()) as jlong }
    }

    /// On-device counterpart of `engine-wasm::bake()` — parses a Composition (not a Scene),
    /// lowers it with `font_bytes` as the `"default"` font, and stores the resulting Scene.
    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererSceneCreateFromComposition<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        comp_json: JByteArray<'local>,
        font_bytes: JByteArray<'local>,
        w: jint,
        h: jint,
        fps: jfloat,
        bg: JString<'local>,
    ) -> jlong {
        let comp_bytes = match env.convert_byte_array(&comp_json) {
            Ok(bytes) => bytes,
            Err(_) => return 0,
        };
        let font = match env.convert_byte_array(&font_bytes) {
            Ok(bytes) => bytes,
            Err(_) => return 0,
        };
        let bg_string: String = match env.get_string(&bg) {
            Ok(s) => s.into(),
            Err(_) => return 0,
        };
        unsafe {
            super::renderer_scene_create_from_composition(
                comp_bytes.as_ptr(),
                comp_bytes.len(),
                font.as_ptr(),
                font.len(),
                w as u32,
                h as u32,
                fps,
                bg_string.as_ptr(),
                bg_string.len(),
            ) as jlong
        }
    }

    /// Decode `bytes` (PNG/JPEG) and register them under `uri` for `scene_id`'s `Node::Image`.
    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererSetImage<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        scene_id: jlong,
        uri: JString<'local>,
        image_bytes: JByteArray<'local>,
    ) -> jint {
        let uri_string: String = match env.get_string(&uri) {
            Ok(s) => s.into(),
            Err(_) => return super::ERR_INVALID_ARGUMENT,
        };
        let bytes = match env.convert_byte_array(&image_bytes) {
            Ok(bytes) => bytes,
            Err(_) => return super::ERR_INVALID_ARGUMENT,
        };
        unsafe {
            super::renderer_set_image(
                scene_id as u64,
                uri_string.as_ptr(),
                uri_string.len(),
                bytes.as_ptr(),
                bytes.len(),
            )
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererSceneDestroy(
        _env: JNIEnv,
        _class: JClass,
        scene_id: jlong,
    ) {
        super::renderer_scene_destroy(scene_id as u64);
    }

    /// Renders into a plain Rust buffer (never handing Rust-owned memory across the JNI
    /// boundary), then copies out via `SetByteArrayRegion` — one extra copy vs. holding
    /// `GetByteArrayElements` open, but that API's GC/threading rules are easy to violate;
    /// correctness first, revisit only if profiling says this copy actually matters.
    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererFrame<'local>(
        env: JNIEnv<'local>,
        _class: JClass<'local>,
        scene_id: jlong,
        time_ms: jint,
        pixels: JByteArray<'local>,
        w: jint,
        h: jint,
        stride: jint,
        fmt: jint,
    ) -> jint {
        let len = match env.get_array_length(&pixels) {
            Ok(len) => len as usize,
            Err(_) => return super::ERR_INVALID_ARGUMENT,
        };
        let mut buf = vec![0u8; len];
        let result = unsafe {
            super::renderer_frame(
                scene_id as u64,
                time_ms as u32,
                buf.as_mut_ptr(),
                w as u32,
                h as u32,
                stride as u32,
                fmt as u32,
            )
        };
        if result == super::OK {
            // SAFETY: `jbyte` is `i8`; reinterpreting a `u8` buffer as `i8` is a same-size,
            // same-alignment bit-pattern reinterpret, not a value conversion.
            let signed: &[i8] = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const i8, buf.len()) };
            if env.set_byte_array_region(&pixels, 0, signed).is_err() {
                return super::ERR_BUFFER;
            }
        }
        result
    }

    struct SurfaceRegistry {
        next_id: u64,
        windows: HashMap<u64, NativeWindow>,
    }

    fn surface_registry() -> &'static Mutex<SurfaceRegistry> {
        static REGISTRY: OnceLock<Mutex<SurfaceRegistry>> = OnceLock::new();
        REGISTRY.get_or_init(|| Mutex::new(SurfaceRegistry { next_id: 1, windows: HashMap::new() }))
    }

    /// Wrap a Kotlin `Surface` (from a `SurfaceView`) as an `ANativeWindow`, forcing RGBA_8888
    /// (so the buffer's byte order always matches `render_scene`'s straight output — no BGRA
    /// swizzle needed on this path) and an explicit `w`x`h` buffer resolution *independent of
    /// the View's actual on-screen size* — Android scales to fit when compositing, so preview
    /// resolution stays decoupled from output resolution (architecture doc §6) instead of
    /// being whatever dp size the view happens to be laid out at.
    /// Returns 0 on failure (matches `renderer_scene_create`'s "0 = invalid" convention).
    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererSurfaceAttach<'local>(
        env: JNIEnv<'local>,
        _class: JClass<'local>,
        surface: JObject<'local>,
        w: jint,
        h: jint,
    ) -> jlong {
        let window = unsafe { NativeWindow::from_surface(env.get_raw(), surface.as_raw()) };
        let Some(window) = window else { return 0 };
        if window.set_buffers_geometry(w, h, Some(HardwareBufferFormat::R8G8B8A8_UNORM)).is_err() {
            return 0;
        }

        let mut registry = match surface_registry().lock() {
            Ok(registry) => registry,
            Err(_) => return 0,
        };
        let id = registry.next_id;
        registry.next_id = registry.next_id.wrapping_add(1).max(1);
        registry.windows.insert(id, window);
        id as jlong
    }

    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererSurfaceDetach(
        _env: JNIEnv,
        _class: JClass,
        surface_id: jlong,
    ) {
        if let Ok(mut registry) = surface_registry().lock() {
            registry.windows.remove(&(surface_id as u64));
        }
    }

    /// Zero-JNI-copy present: lock the surface's next buffer and write `render_scene`'s pixels
    /// straight into that native memory (no byte[] crosses the JNI boundary at all — contrast
    /// with `rendererFrame` above, whose whole job is marshaling pixels *through* JNI). Unlocks
    /// and posts to the screen when `lock_guard` drops. One remaining internal copy (the
    /// `Pixmap` `render_scene` returns, into the locked buffer) — true in-place rasterization
    /// would need `render_scene` itself to draw into a caller `PixmapMut`, a change to the
    /// shared `renderer` crate this doesn't make.
    #[no_mangle]
    pub extern "system" fn Java_expo_modules_mintuberenderer_RustBridge_rendererPresentFrame(
        _env: JNIEnv,
        _class: JClass,
        surface_id: jlong,
        scene_id: jlong,
        time_ms: jint,
    ) -> jint {
        let surfaces = match surface_registry().lock() {
            Ok(surfaces) => surfaces,
            Err(_) => return super::ERR_LOCK,
        };
        let Some(window) = surfaces.windows.get(&(surface_id as u64)) else {
            return super::ERR_INVALID_ARGUMENT;
        };

        let scenes = match super::registry().lock() {
            Ok(scenes) => scenes,
            Err(_) => return super::ERR_LOCK,
        };
        let Some(entry) = scenes.scenes.get(&(scene_id as u64)) else {
            return super::ERR_UNKNOWN_SCENE;
        };

        let mut buffer = match window.lock(None) {
            Ok(buffer) => buffer,
            Err(_) => return super::ERR_BUFFER,
        };
        if buffer.width() as u32 != entry.scene.width || buffer.height() as u32 != entry.scene.height {
            return super::ERR_SIZE_MISMATCH;
        }
        let row_bytes = buffer.width() * 4;
        let stride_bytes = buffer.stride() * 4;
        let Some(dest) = buffer.bytes() else { return super::ERR_BUFFER };

        let frame = time_ms as f32 * entry.scene.fps / 1000.0;
        let pixmap = renderer::render_scene_with_media(&entry.scene, frame, &entry.media);
        let source = pixmap.data(); // premultiplied RGBA8, tight rows (stride == width*4)

        for (source_row, dest_row) in source.chunks_exact(row_bytes).zip(dest.chunks_exact_mut(stride_bytes)) {
            // SAFETY: `dest_row[..row_bytes]` is exactly `row_bytes` bytes of caller (Android
            // compositor) memory, valid for writes for the lifetime of `buffer`; `source_row` is
            // `row_bytes` initialized bytes from `pixmap`. Non-overlapping (distinct allocations).
            unsafe {
                std::ptr::copy_nonoverlapping(source_row.as_ptr(), dest_row.as_mut_ptr() as *mut u8, row_bytes);
            }
        }
        super::OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene_json(width: u32, height: u32) -> Vec<u8> {
        format!(
            r##"{{"fps":30,"width":{width},"height":{height},"bg":"#000000","root":{{"type":"group"}}}}"##
        ).into_bytes()
    }

    #[test]
    fn create_render_and_destroy_scene() {
        let json = scene_json(2, 2);
        let id = unsafe { renderer_scene_create(json.as_ptr(), json.len()) };
        assert_ne!(id, 0);

        let mut output = [0u8; 2 * 2 * 4];
        let result = unsafe { renderer_frame(id, 0, output.as_mut_ptr(), 2, 2, 8, FORMAT_RGBA) };
        assert_eq!(result, OK);
        assert_eq!(output, [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);

        renderer_scene_destroy(id);
        let result = unsafe { renderer_frame(id, 0, output.as_mut_ptr(), 2, 2, 8, FORMAT_RGBA) };
        assert_eq!(result, ERR_UNKNOWN_SCENE);
    }

    #[test]
    fn frame_swizzles_rgba_to_bgra_and_preserves_stride_padding() {
        let json = format!(
            r##"{{"fps":30,"width":1,"height":1,"bg":"#123456","root":{{"type":"group"}}}}"##
        ).into_bytes();
        let id = unsafe { renderer_scene_create(json.as_ptr(), json.len()) };
        let mut output = [0xFFu8; 8]; // stride=8, but the pixel row is only 4 bytes
        let result = unsafe { renderer_frame(id, 0, output.as_mut_ptr(), 1, 1, 8, FORMAT_BGRA) };
        assert_eq!(result, OK);
        assert_eq!(&output[..4], &[0x56, 0x34, 0x12, 0xFF]); // #123456 RGB -> BGRA
        assert_eq!(&output[4..], &[0, 0, 0, 0]); // stride padding zeroed, not left as 0xFF
        renderer_scene_destroy(id);
    }

    #[test]
    fn renderer_scene_create_rejects_malformed_json() {
        let bad = b"{not json";
        let id = unsafe { renderer_scene_create(bad.as_ptr(), bad.len()) };
        assert_eq!(id, 0);
    }

    #[test]
    fn renderer_frame_rejects_size_mismatch() {
        let json = scene_json(4, 4);
        let id = unsafe { renderer_scene_create(json.as_ptr(), json.len()) };
        let mut output = [0u8; 2 * 2 * 4];
        // scene is 4x4, caller asks for 2x2 — must not silently render at the wrong size
        let result = unsafe { renderer_frame(id, 0, output.as_mut_ptr(), 2, 2, 8, FORMAT_RGBA) };
        assert_eq!(result, ERR_SIZE_MISMATCH);
        renderer_scene_destroy(id);
    }

    fn font_bytes() -> Vec<u8> {
        std::fs::read("../typography/assets/BeVietnamPro-Regular.ttf").expect("read test font")
    }

    #[test]
    fn create_from_composition_lowers_text_and_renders_ink() {
        let comp = br##"{
            "type": "textblock",
            "blockWidth": 900.0,
            "runs": [{"text": "Hi", "sizeClass": "med", "fill": "#FFFFFF"}]
        }"##;
        let font = font_bytes();
        let bg = b"#000000";
        let id = unsafe {
            renderer_scene_create_from_composition(
                comp.as_ptr(), comp.len(),
                font.as_ptr(), font.len(),
                200, 200, 30.0,
                bg.as_ptr(), bg.len(),
            )
        };
        assert_ne!(id, 0, "composition should lower and produce a scene");

        let mut output = vec![0u8; 200 * 200 * 4];
        let result = unsafe { renderer_frame(id, 0, output.as_mut_ptr(), 200, 200, 200 * 4, FORMAT_RGBA) };
        assert_eq!(result, OK);
        assert!(output.chunks_exact(4).any(|p| p[0] > 100 || p[1] > 100 || p[2] > 100), "expected some white-ish glyph ink, got an all-black frame");
        renderer_scene_destroy(id);
    }

    #[test]
    fn create_from_composition_rejects_malformed_json() {
        let bad = b"{not json";
        let font = font_bytes();
        let bg = b"#000000";
        let id = unsafe {
            renderer_scene_create_from_composition(
                bad.as_ptr(), bad.len(),
                font.as_ptr(), font.len(),
                200, 200, 30.0,
                bg.as_ptr(), bg.len(),
            )
        };
        assert_eq!(id, 0);
    }

    #[test]
    fn set_image_registers_media_and_render_draws_it() {
        let mut solid_red = tiny_skia::Pixmap::new(4, 4).unwrap();
        solid_red.fill(tiny_skia::Color::from_rgba8(220, 20, 20, 255));
        let png = solid_red.encode_png().expect("encode test png");

        let json = br##"{"fps":30,"width":8,"height":8,"bg":"#000000",
            "root":{"type":"group","children":[
                {"type":"image","x":0,"y":0,"w":8,"h":8,"uri":"bg"}
            ]}}"##;
        let id = unsafe { renderer_scene_create(json.as_ptr(), json.len()) };
        assert_ne!(id, 0);

        // before set_image: "bg" isn't registered, so the Image node is a no-op (black bg)
        let mut before = [0u8; 8 * 8 * 4];
        unsafe { renderer_frame(id, 0, before.as_mut_ptr(), 8, 8, 8 * 4, FORMAT_RGBA) };
        assert!(before.chunks_exact(4).all(|p| p[0] < 50), "no red before set_image");

        let uri = b"bg";
        let result = unsafe { renderer_set_image(id, uri.as_ptr(), uri.len(), png.as_ptr(), png.len()) };
        assert_eq!(result, OK);

        let mut after = [0u8; 8 * 8 * 4];
        unsafe { renderer_frame(id, 0, after.as_mut_ptr(), 8, 8, 8 * 4, FORMAT_RGBA) };
        assert!(after.chunks_exact(4).all(|p| p[0] > 150 && p[1] < 60 && p[2] < 60), "expected red-ish image after set_image, got {:?}", &after[..4]);
        renderer_scene_destroy(id);
    }

    #[test]
    fn set_image_rejects_unknown_scene() {
        let png = {
            let mut pm = tiny_skia::Pixmap::new(1, 1).unwrap();
            pm.fill(tiny_skia::Color::BLACK);
            pm.encode_png().unwrap()
        };
        let uri = b"bg";
        let result = unsafe { renderer_set_image(999, uri.as_ptr(), uri.len(), png.as_ptr(), png.len()) };
        assert_eq!(result, ERR_UNKNOWN_SCENE);
    }
}
