package expo.modules.mintuberenderer

/**
 * The one place `System.loadLibrary` + `external fun` live for this module — both the Expo
 * Module (infrequent createScene/destroyScene calls) and the native View's own per-frame draw
 * loop (renderFrame, called directly from `onDraw`, never through the JS bridge) call through
 * here. Names/signatures must match the `Java_expo_modules_mintuberenderer_RustBridge_*` symbols
 * exported from crates/renderer-ffi's Android-only cfg block.
 */
object RustBridge {
  init {
    System.loadLibrary("renderer_ffi")
  }

  external fun rendererSceneCreate(json: ByteArray): Long
  external fun rendererSceneDestroy(sceneId: Long)
  external fun rendererFrame(sceneId: Long, timeMs: Int, pixels: ByteArray, w: Int, h: Int, stride: Int, fmt: Int): Int
}
