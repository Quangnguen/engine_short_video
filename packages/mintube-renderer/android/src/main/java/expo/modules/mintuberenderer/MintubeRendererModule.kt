package expo.modules.mintuberenderer

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

class MintubeRendererModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("MintubeRenderer")

    // Thin JS-facing wrappers, only for smoke-testing the JNI bridge (build-order step 2) —
    // still handy for one-off scene inspection. The real per-frame hot path is the View below.
    Function("createScene") { json: String ->
      RustBridge.rendererSceneCreate(json.toByteArray(Charsets.UTF_8)).toDouble()
    }

    Function("destroyScene") { sceneId: Double ->
      RustBridge.rendererSceneDestroy(sceneId.toLong())
    }

    Function("renderFrameBytes") { sceneId: Double, timeMs: Int, w: Int, h: Int ->
      val stride = w * 4
      val pixels = ByteArray(stride * h)
      val result = RustBridge.rendererFrame(sceneId.toLong(), timeMs, pixels, w, h, stride, 0)
      if (result != 0) {
        throw Exception("renderFrame failed with code $result")
      }
      pixels
    }

    // Preview v2 (architecture doc §5): a native view with its own Choreographer-driven draw
    // loop, calling renderer_frame directly from onDraw — no JS in the per-frame path.
    View(MintubeRendererView::class) {
      Prop("sceneJson") { view: MintubeRendererView, json: String ->
        view.setSceneJson(json)
      }
      // {compositionJson, fontBase64, bg?, imageUri?, imageBase64?} as one JSON string — see
      // MintubeRendererView.setSource for why this is one blob instead of several props.
      Prop("source") { view: MintubeRendererView, json: String ->
        view.setSource(json)
      }
    }
  }
}
