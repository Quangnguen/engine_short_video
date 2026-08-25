package expo.modules.mintuberenderer

import android.view.Surface

/**
 * The one place `System.loadLibrary` + `external fun` live for this module — both the Expo
 * Module (infrequent createScene/destroyScene calls) and the native View's own per-frame draw
 * loop call through here. Names/signatures must match the
 * `Java_expo_modules_mintuberenderer_RustBridge_*` symbols exported from crates/renderer-ffi's
 * Android-only cfg block.
 */
object RustBridge {
  init {
    System.loadLibrary("renderer_ffi")
  }

  external fun rendererSceneCreate(json: ByteArray): Long
  external fun rendererSceneDestroy(sceneId: Long)

  /** On-device counterpart of `engine-wasm::bake()` — lowers a Composition (TextBlock/
   * Captions/Group, not a render-ready Scene) with `fontBytes` as the "default" font. */
  external fun rendererSceneCreateFromComposition(compJson: ByteArray, fontBytes: ByteArray, w: Int, h: Int, fps: Float, bg: String): Long

  /** Decode PNG/JPEG `imageBytes` and register them under `uri` for `sceneId`'s `Node::Image`. */
  external fun rendererSetImage(sceneId: Long, uri: String, imageBytes: ByteArray): Int

  /** Copies pixels through a JNI byte[] — simple, but two copies per frame. Kept for one-off
   * calls (e.g. inspecting a single frame from JS); the live View below uses the surface path. */
  external fun rendererFrame(sceneId: Long, timeMs: Int, pixels: ByteArray, w: Int, h: Int, stride: Int, fmt: Int): Int

  /** Wrap `surface` as an ANativeWindow at an explicit `w`x`h` buffer resolution (independent
   * of the View's on-screen size — Android scales to fit). Returns a surface id (0 on failure,
   * or if the Surface isn't valid yet). */
  external fun rendererSurfaceAttach(surface: Surface, w: Int, h: Int): Long
  external fun rendererSurfaceDetach(surfaceId: Long)

  /** Zero-JNI-copy present: renders straight into the surface's locked buffer and posts it —
   * no pixel bytes cross the JNI boundary. This is what the View's draw loop calls every frame. */
  external fun rendererPresentFrame(surfaceId: Long, sceneId: Long, timeMs: Int): Int
}
