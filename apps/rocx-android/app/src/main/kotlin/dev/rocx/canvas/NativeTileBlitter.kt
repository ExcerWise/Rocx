package dev.rocx.canvas

import android.graphics.Bitmap

/**
 * JNI bridge for blitting straight-RGBA8 pixel arrays into Android [Bitmap] buffers.
 */
object NativeTileBlitter {
    init {
        System.loadLibrary("rocx_android")
    }

    /**
     * Copies straight-RGBA8 [rgbaPixels] (`widthPx * heightPx * 4` bytes) into a mutable
     * `ARGB_8888` [bitmap] locked via `libjnigraphics`.
     *
     * Matches `Java_dev_rocx_canvas_NativeTileBlitter_nativeBlitRgbaToBitmap` in `bitmap_jni.rs`.
     * Returns `true` on success; throws [IllegalArgumentException] on invalid dimensions or format.
     */
    @JvmStatic
    external fun nativeBlitRgbaToBitmap(
        bitmap: Bitmap,
        rgbaPixels: ByteArray,
        widthPx: Int,
        heightPx: Int,
    ): Boolean
}
