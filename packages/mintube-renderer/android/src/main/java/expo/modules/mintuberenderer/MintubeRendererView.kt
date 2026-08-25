package expo.modules.mintuberenderer

import android.content.Context
import android.util.Base64
import android.view.Choreographer
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.views.ExpoView
import org.json.JSONObject

/**
 * Preview v2, zero-copy (architecture doc §5/§3.3): a `SurfaceView`'s own display loop calls
 * `RustBridge.rendererPresentFrame` directly from `Choreographer`, which renders straight into
 * the `Surface`'s locked native buffer (`ANativeWindow_lock`) — no pixel bytes cross the JNI
 * boundary, unlike the `renderFrame`+`Bitmap.setPixels` path. No JS in the per-frame loop either
 * way; this just also drops the two pixel-buffer copies that path still had.
 */
class MintubeRendererView(context: Context, appContext: AppContext) : ExpoView(context, appContext), SurfaceHolder.Callback {
  private val surfaceView = SurfaceView(context)
  private var surfaceId: Long = 0
  private var sceneId: Long = 0
  private var running = false
  private var startedAtNanos: Long = 0

  private var currentSurface: Surface? = null
  private var source: JSONObject? = null
  private var rawSceneJson: String? = null

  private val choreographer = Choreographer.getInstance()
  private val frameCallback = object : Choreographer.FrameCallback {
    override fun doFrame(frameTimeNanos: Long) {
      if (!running) return
      if (startedAtNanos == 0L) startedAtNanos = frameTimeNanos
      if (sceneId != 0L && surfaceId != 0L) {
        val timeMs = ((frameTimeNanos - startedAtNanos) / 1_000_000).toInt()
        RustBridge.rendererPresentFrame(surfaceId, sceneId, timeMs)
      }
      choreographer.postFrameCallback(this)
    }
  }

  init {
    addView(surfaceView, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    surfaceView.holder.addCallback(this)
  }

  /**
   * A Composition (+ font, + optional image) to lower and render on-device, from a JSON blob
   * shaped `{compositionJson, fontBase64, width, height, bg?, imageUri?, imageBase64?}` — one
   * Prop instead of several so there's no ordering hazard between which field arrives first.
   * `width`/`height` are the actual render-target resolution (e.g. 1080x1920), independent of
   * whatever dp size the view is laid out at on screen — see `rendererSurfaceAttach`.
   */
  fun setSource(json: String) {
    rawSceneJson = null
    source = JSONObject(json)
    trySetup()
  }

  /** A render-ready ir::scene::Scene, JSON-encoded (no text lowering) — for pre-baked scenes,
   * bypassing the Composition path above. `width`/`height` come from the Scene JSON itself. */
  fun setSceneJson(json: String) {
    source = null
    rawSceneJson = json
    trySetup()
  }

  override fun surfaceCreated(holder: SurfaceHolder) {
    currentSurface = holder.surface
    trySetup()
  }

  /** Runs once both a `Surface` and a pending scene (`source` or `rawSceneJson`) are available —
   * order isn't guaranteed (a Prop can apply before or after the native surface exists), so
   * every entry point calls this. */
  private fun trySetup() {
    val surface = currentSurface ?: return
    val raw = rawSceneJson
    val src = source

    val w: Int
    val h: Int
    if (raw != null) {
      val obj = JSONObject(raw)
      w = obj.getInt("width")
      h = obj.getInt("height")
    } else if (src != null) {
      w = src.getInt("width")
      h = src.getInt("height")
    } else {
      return
    }

    if (surfaceId != 0L) RustBridge.rendererSurfaceDetach(surfaceId)
    surfaceId = RustBridge.rendererSurfaceAttach(surface, w, h)

    if (sceneId != 0L) RustBridge.rendererSceneDestroy(sceneId)
    if (raw != null) {
      sceneId = RustBridge.rendererSceneCreate(raw.toByteArray(Charsets.UTF_8))
    } else if (src != null) {
      val compositionJson = src.getString("compositionJson").toByteArray(Charsets.UTF_8)
      val fontBytes = Base64.decode(src.getString("fontBase64"), Base64.DEFAULT)
      val bg = src.optString("bg", "#000000")
      sceneId = RustBridge.rendererSceneCreateFromComposition(compositionJson, fontBytes, w, h, 30f, bg)

      if (sceneId != 0L && src.has("imageUri") && src.has("imageBase64")) {
        val uri = src.getString("imageUri")
        val imageBytes = Base64.decode(src.getString("imageBase64"), Base64.DEFAULT)
        RustBridge.rendererSetImage(sceneId, uri, imageBytes)
      }
    }
    startedAtNanos = 0

    if (!running) {
      running = true
      choreographer.postFrameCallback(frameCallback)
    }
  }

  override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
    // Buffer geometry is forced explicitly in rendererSurfaceAttach (independent of the on-
    // screen size Android reports here), so there's nothing to react to on resize.
  }

  override fun surfaceDestroyed(holder: SurfaceHolder) {
    running = false
    choreographer.removeFrameCallback(frameCallback)
    currentSurface = null
    if (surfaceId != 0L) {
      RustBridge.rendererSurfaceDetach(surfaceId)
      surfaceId = 0
    }
  }

  override fun onDetachedFromWindow() {
    running = false
    choreographer.removeFrameCallback(frameCallback)
    if (sceneId != 0L) {
      RustBridge.rendererSceneDestroy(sceneId)
      sceneId = 0
    }
    super.onDetachedFromWindow()
  }
}
