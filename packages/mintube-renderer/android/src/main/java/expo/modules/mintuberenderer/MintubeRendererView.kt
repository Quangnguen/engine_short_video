package expo.modules.mintuberenderer

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.view.Choreographer
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.views.ExpoView
import java.nio.ByteBuffer
import java.nio.ByteOrder

private const val FORMAT_BGRA = 1

/**
 * Preview v2 (architecture doc §5): a native view with its own display loop, calling
 * `renderer_frame` directly from `onDraw` — no JS in the per-frame path. `Choreographer` drives
 * one redraw per display vsync; each redraw renders straight into a caller-owned byte buffer,
 * reinterpreted as an `IntArray` for `Bitmap.setPixels` (BGRA little-endian bytes == 0xAARRGGBB
 * ints, which is exactly what `Bitmap.setPixels` expects — see the byte-order note below).
 */
class MintubeRendererView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  private var sceneId: Long = 0
  private var bitmap: Bitmap? = null
  private var pixelBytes: ByteArray? = null
  private var startedAtNanos: Long = 0
  private var attached = false

  private val choreographer = Choreographer.getInstance()
  private val frameCallback = object : Choreographer.FrameCallback {
    override fun doFrame(frameTimeNanos: Long) {
      if (!attached) return
      invalidate()
      choreographer.postFrameCallback(this)
    }
  }

  /** Swap in a new scene (destroying the old one, if any) and restart the clock at frame 0. */
  fun setSceneJson(json: String) {
    if (sceneId != 0L) RustBridge.rendererSceneDestroy(sceneId)
    sceneId = RustBridge.rendererSceneCreate(json.toByteArray(Charsets.UTF_8))
    startedAtNanos = 0
    invalidate()
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    attached = true
    choreographer.postFrameCallback(frameCallback)
  }

  override fun onDetachedFromWindow() {
    attached = false
    choreographer.removeFrameCallback(frameCallback)
    if (sceneId != 0L) {
      RustBridge.rendererSceneDestroy(sceneId)
      sceneId = 0
    }
    super.onDetachedFromWindow()
  }

  override fun onDraw(canvas: Canvas) {
    super.onDraw(canvas)
    val w = width
    val h = height
    if (sceneId == 0L || w <= 0 || h <= 0) {
      canvas.drawColor(Color.BLACK)
      return
    }

    var bmp = bitmap
    if (bmp == null || bmp.width != w || bmp.height != h) {
      bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
      bitmap = bmp
    }

    val stride = w * 4
    var bytes = pixelBytes
    if (bytes == null || bytes.size != stride * h) {
      bytes = ByteArray(stride * h)
      pixelBytes = bytes
    }

    if (startedAtNanos == 0L) startedAtNanos = System.nanoTime()
    val timeMs = ((System.nanoTime() - startedAtNanos) / 1_000_000).toInt()

    val result = RustBridge.rendererFrame(sceneId, timeMs, bytes, w, h, stride, FORMAT_BGRA)
    if (result != 0) {
      canvas.drawColor(Color.BLACK)
      return
    }

    // BGRA bytes [B,G,R,A] read as a little-endian int give 0xAARRGGBB — Bitmap.setPixels'
    // expected packed-ARGB format — so this is a reinterpret, not a per-pixel conversion.
    val ints = IntArray(w * h)
    ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asIntBuffer().get(ints)
    bmp.setPixels(ints, 0, w, 0, 0, w, h)
    canvas.drawBitmap(bmp, 0f, 0f, null)
  }
}
