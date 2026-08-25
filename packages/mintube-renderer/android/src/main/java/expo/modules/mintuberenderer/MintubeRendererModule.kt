package expo.modules.mintuberenderer

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

class MintubeRendererModule : Module() {
  companion object {
    init {
      System.loadLibrary("renderer_ffi")
    }
  }

  // Names/signatures must match the `Java_expo_modules_mintuberenderer_MintubeRendererModule_*`
  // symbols exported from crates/renderer-ffi (Android-only cfg block).
  private external fun rendererSceneCreate(json: ByteArray): Long
  private external fun rendererSceneDestroy(sceneId: Long)
  private external fun rendererFrame(sceneId: Long, timeMs: Int, pixels: ByteArray, w: Int, h: Int, stride: Int, fmt: Int): Int

  override fun definition() = ModuleDefinition {
    Name("MintubeRenderer")

    // Thin JS-facing wrappers, only for smoke-testing the JNI bridge end to end (build-order
    // step 2). The real per-frame hot path belongs in a native View's own draw loop (step 4) —
    // Expo Modules `Function` calls marshal through the JS bridge, too slow at 30-60 calls/sec.
    Function("createScene") { json: String ->
      rendererSceneCreate(json.toByteArray(Charsets.UTF_8)).toDouble()
    }

    Function("destroyScene") { sceneId: Double ->
      rendererSceneDestroy(sceneId.toLong())
    }

    Function("renderFrameBytes") { sceneId: Double, timeMs: Int, w: Int, h: Int ->
      val stride = w * 4
      val pixels = ByteArray(stride * h)
      val result = rendererFrame(sceneId.toLong(), timeMs, pixels, w, h, stride, 0)
      if (result != 0) {
        throw Exception("renderFrame failed with code $result")
      }
      pixels
    }
  }
}
