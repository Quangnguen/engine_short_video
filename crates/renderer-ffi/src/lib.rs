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

use ir::scene::Scene;

const FORMAT_RGBA: u32 = 0;
const FORMAT_BGRA: u32 = 1;

const OK: i32 = 0;
const ERR_INVALID_ARGUMENT: i32 = -1;
const ERR_UNKNOWN_SCENE: i32 = -2;
const ERR_SIZE_MISMATCH: i32 = -3;
const ERR_BUFFER: i32 = -4;
const ERR_LOCK: i32 = -6;

struct Registry {
    next_id: u64,
    scenes: HashMap<u64, Scene>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry { next_id: 1, scenes: HashMap::new() }))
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
    let id = registry.next_id;
    registry.next_id = registry.next_id.wrapping_add(1).max(1);
    registry.scenes.insert(id, scene);
    id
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
    let scene = match registry_guard.scenes.get(&scene_id) {
        Some(scene) => scene,
        None => return ERR_UNKNOWN_SCENE,
    };
    if scene.width != w || scene.height != h {
        return ERR_SIZE_MISMATCH;
    }

    let frame = time_ms as f32 * scene.fps / 1000.0;
    let pixmap = renderer::render_scene(scene, frame);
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
    use jni::objects::{JByteArray, JClass};
    use jni::sys::{jint, jlong};
    use jni::JNIEnv;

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
}
