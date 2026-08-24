use std::collections::HashMap;
use std::slice;
use std::sync::{Mutex, OnceLock};

use ir::scene::Scene;

const FORMAT_RGBA: u32 = 0;
const FORMAT_BGRA: u32 = 1;

const OK: i32 = 0;
const ERR_INVALID_ARGUMENT: i32 = -1;
const ERR_UNKNOWN_SCENE: i32 = -2;
const ERR_BUFFER: i32 = -4;
const ERR_RENDER: i32 = -5;
const ERR_LOCK: i32 = -6;

struct Registry {
    next_id: u64,
    scenes: HashMap<u64, Scene>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry { next_id: 1, scenes: HashMap::new() }))
}

/// Store a validated Scene JSON document and return its process-local id.
/// Returns 0 when the input is null, invalid UTF-8, invalid JSON, or fails validation.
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
    if scene.validate().is_err() {
        return 0;
    }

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
/// `time_ms` is converted to the Scene's frame coordinate using its FPS. `fmt` is 0 for
/// RGBA and 1 for BGRA. Returns 0 on success and a negative error code otherwise.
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
        return ERR_BUFFER;
    }

    let frame = time_ms as f32 * scene.fps / 1000.0;
    let tight_len = match (w as usize).checked_mul(h as usize).and_then(|size| size.checked_mul(4)) {
        Some(size) => size,
        None => return ERR_BUFFER,
    };
    let mut tight = vec![0u8; tight_len];
    if renderer::render_scene_into(scene, frame, &mut tight).is_err() {
        return ERR_RENDER;
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    fn scene_json(width: u32, height: u32) -> Vec<u8> {
        format!(
            r##"{{"version":1,"fps":30,"width":{width},"height":{height},"bg":"#000000","root":{{"type":"group"}}}}"##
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
            r##"{{"version":1,"fps":30,"width":1,"height":1,"bg":"#123456","root":{{"type":"group"}}}}"##
        ).into_bytes();
        let id = unsafe { renderer_scene_create(json.as_ptr(), json.len()) };
        let mut output = [0xFFu8; 8];
        let result = unsafe { renderer_frame(id, 0, output.as_mut_ptr(), 1, 1, 8, FORMAT_BGRA) };
        assert_eq!(result, OK);
        assert_eq!(&output[..4], &[0x56, 0x34, 0x12, 0xFF]);
        assert_eq!(&output[4..], &[0, 0, 0, 0]);
        renderer_scene_destroy(id);
    }
}
