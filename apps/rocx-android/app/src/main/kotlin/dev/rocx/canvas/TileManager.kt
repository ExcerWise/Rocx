package dev.rocx.canvas

import android.content.ComponentCallbacks2
import android.graphics.Bitmap
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidTileRequest
import kotlin.math.ceil
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Tile descriptor produced by [TilePlanner] in scaled page-pixel coordinates.
 */
data class TileSpec(
    val pageIndex: Int,
    val scaleMilli: Int,
    val scaleFactor: Double,
    val originXPx: Int,
    val originYPx: Int,
    val widthPx: Int,
    val heightPx: Int,
) {
    val byteSize: Long
        get() = widthPx.toLong() * heightPx.toLong() * 4L
}

/**
 * Unique cache key for rasterized page tiles within a document layout generation.
 */
data class TileCacheKey(
    val generation: Long,
    val pageIndex: Int,
    val scaleMilli: Int,
    val originXPx: Int,
    val originYPx: Int,
    val widthPx: Int,
    val heightPx: Int,
)

/**
 * Pure Kotlin helper for viewport tile grid calculation, scale quantization, and memory trim ratios.
 */
object TilePlanner {
    const val TILE_SIZE_PX: Int = 512
    const val DEFAULT_CACHE_BUDGET_BYTES: Long = 64L * 1024L * 1024L
    const val MIN_SCALE_FACTOR: Double = 0.15
    const val MAX_SCALE_FACTOR: Double = 8.0
    private const val PREVIEW_MIN_SCALE: Double = 0.25
    private const val PREVIEW_MAX_SCALE: Double = 2.0

    /**
     * Quantizes a raw raster scale factor (`px / pt`) into stable steps to avoid cache thrashing.
     * During interactive pinch gestures (`isPreview = true`), scales down to fast preview steps.
     */
    fun quantizeScale(rawScale: Double, isPreview: Boolean): Double {
        if (!rawScale.isFinite() || rawScale <= 0.0) {
            return 1.0
        }
        return if (isPreview) {
            val reduced = (rawScale * 0.65).coerceIn(PREVIEW_MIN_SCALE, min(PREVIEW_MAX_SCALE, rawScale))
            val quantized = (reduced * 8.0).roundToInt() / 8.0
            quantized.coerceIn(MIN_SCALE_FACTOR, MAX_SCALE_FACTOR)
        } else {
            val clamped = rawScale.coerceIn(MIN_SCALE_FACTOR, MAX_SCALE_FACTOR)
            val quantized = (clamped * 20.0).roundToInt() / 20.0
            quantized.coerceIn(MIN_SCALE_FACTOR, MAX_SCALE_FACTOR)
        }
    }

    /**
     * Converts a quantized scale factor into milli-units for deterministic cache keys.
     */
    fun scaleToMilli(scaleFactor: Double): Int =
        (scaleFactor * 1000.0).roundToInt().coerceAtLeast(1)

    /**
     * Computes the ordered list of [TileSpec]s intersecting the visible rectangle
     * `[visLeftPx, visTopPx, visRightPx, visBottomPx]` in scaled page space.
     */
    fun computeVisibleTiles(
        pageIndex: Int,
        pageWidthPt: Double,
        pageHeightPt: Double,
        scaleFactor: Double,
        visLeftPx: Int,
        visTopPx: Int,
        visRightPx: Int,
        visBottomPx: Int,
        tileSizePx: Int = TILE_SIZE_PX,
    ): List<TileSpec> {
        if (pageIndex < 0 || !pageWidthPt.isFinite() || !pageHeightPt.isFinite() ||
            pageWidthPt <= 0.0 || pageHeightPt <= 0.0 || !scaleFactor.isFinite() ||
            scaleFactor <= 0.0 || tileSizePx <= 0
        ) {
            return emptyList()
        }

        val clampedScale = scaleFactor.coerceIn(MIN_SCALE_FACTOR, MAX_SCALE_FACTOR)
        val scaleMilli = scaleToMilli(clampedScale)
        val pageWidthPx = ceil(pageWidthPt * clampedScale).toInt().coerceAtLeast(1)
        val pageHeightPx = ceil(pageHeightPt * clampedScale).toInt().coerceAtLeast(1)

        val left = visLeftPx.coerceIn(0, pageWidthPx)
        val top = visTopPx.coerceIn(0, pageHeightPx)
        val right = visRightPx.coerceIn(0, pageWidthPx)
        val bottom = visBottomPx.coerceIn(0, pageHeightPx)
        if (right <= left || bottom <= top) {
            return emptyList()
        }

        val colStart = left / tileSizePx
        val colEnd = (right - 1) / tileSizePx
        val rowStart = top / tileSizePx
        val rowEnd = (bottom - 1) / tileSizePx

        val tiles = ArrayList<TileSpec>((rowEnd - rowStart + 1) * (colEnd - colStart + 1))
        for (row in rowStart..rowEnd) {
            val originY = row * tileSizePx
            val tileH = min(tileSizePx, pageHeightPx - originY)
            if (tileH <= 0) continue
            for (col in colStart..colEnd) {
                val originX = col * tileSizePx
                val tileW = min(tileSizePx, pageWidthPx - originX)
                if (tileW <= 0) continue
                tiles += TileSpec(
                    pageIndex = pageIndex,
                    scaleMilli = scaleMilli,
                    scaleFactor = clampedScale,
                    originXPx = originX,
                    originYPx = originY,
                    widthPx = tileW,
                    heightPx = tileH,
                )
            }
        }
        return tiles
    }

    /**
     * Returns the target cache byte budget for a given `ComponentCallbacks2.TRIM_MEMORY_*` level.
     */
    fun targetBytesForTrimLevel(
        level: Int,
        currentBytes: Long,
        maxBudgetBytes: Long,
    ): Long {
        val safeMax = maxBudgetBytes.coerceAtLeast(0L)
        val safeCurrent = currentBytes.coerceAtLeast(0L)
        return when {
            level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN ||
                level == ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL ||
                level >= ComponentCallbacks2.TRIM_MEMORY_COMPLETE -> 0L

            level == ComponentCallbacks2.TRIM_MEMORY_MODERATE ||
                level == ComponentCallbacks2.TRIM_MEMORY_BACKGROUND ||
                level == ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW ||
                level == ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE -> {
                min(safeMax / 2L, safeCurrent / 2L)
            }

            else -> safeMax
        }
    }
}

/**
 * Pure Kotlin bounded-byte LRU bookkeeper that tracks entry sizes and reports evicted entries.
 */
class TileLruBookkeeper<K, V>(
    val maxBytes: Long = TilePlanner.DEFAULT_CACHE_BUDGET_BYTES,
) {
    private data class Entry<V>(val value: V, val byteSize: Long)

    private val map = LinkedHashMap<K, Entry<V>>(64, 0.75f, true)
    var currentBytes: Long = 0L
        private set

    val size: Int
        get() = map.size

    fun get(key: K): V? = map[key]?.value

    fun containsKey(key: K): Boolean = map.containsKey(key)

    fun snapshotValues(): List<Pair<K, V>> = map.entries.map { it.key to it.value.value }

    /**
     * Inserts or replaces [key] with [value] occupying [byteSize] bytes, returning any evicted
     * `(key, value)` pairs required to stay within [maxBytes].
     */
    fun put(key: K, value: V, byteSize: Long): List<Pair<K, V>> {
        val normalizedBytes = byteSize.coerceAtLeast(0L)
        if (maxBytes <= 0L || normalizedBytes > maxBytes) {
            val evicted = mutableListOf<Pair<K, V>>()
            map.remove(key)?.let { prev ->
                currentBytes -= prev.byteSize
                evicted += key to prev.value
            }
            return evicted
        }

        map.remove(key)?.let { prev ->
            currentBytes -= prev.byteSize
        }
        map[key] = Entry(value, normalizedBytes)
        currentBytes += normalizedBytes
        return trimToBytes(maxBytes)
    }

    /**
     * Evicts least-recently-used entries until [currentBytes] <= [targetBytes].
     */
    fun trimToBytes(targetBytes: Long): List<Pair<K, V>> {
        val cap = targetBytes.coerceAtLeast(0L)
        if (currentBytes <= cap) {
            return emptyList()
        }
        val evicted = mutableListOf<Pair<K, V>>()
        val iterator = map.entries.iterator()
        while (currentBytes > cap && iterator.hasNext()) {
            val eldest = iterator.next()
            currentBytes -= eldest.value.byteSize
            evicted += eldest.key to eldest.value.value
            iterator.remove()
        }
        if (currentBytes < 0L) {
            currentBytes = 0L
        }
        return evicted
    }

    fun clear(): List<Pair<K, V>> {
        if (map.isEmpty()) return emptyList()
        val evicted = map.entries.map { it.key to it.value.value }
        map.clear()
        currentBytes = 0L
        return evicted
    }
}

/**
 * Asynchronous page-tile rasterizer and bounded `ARGB_8888` [Bitmap] LRU cache for one open document.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class TileManager(
    private val doc: AndroidDocumentHandle,
    budgetBytes: Long = TilePlanner.DEFAULT_CACHE_BUDGET_BYTES,
    private val rasterDispatcher: CoroutineDispatcher = Dispatchers.Default.limitedParallelism(4),
) {
    private val lock = Any()
    private val cache = TileLruBookkeeper<TileCacheKey, Bitmap>(budgetBytes)
    private val inFlight = HashMap<TileCacheKey, Job>()
    private val scope = CoroutineScope(SupervisorJob() + rasterDispatcher)

    @Volatile
    private var currentGeneration: Long = 1L

    private val _tileTick = MutableStateFlow(0L)
    val tileTick: StateFlow<Long> = _tileTick.asStateFlow()

    val generation: Long
        get() = currentGeneration

    /**
     * Returns the cached [Bitmap] for [spec] at the active generation, or schedules background
     * rasterization and returns the best available fallback bitmap at a different scale if present.
     */
    fun getOrRequestTile(spec: TileSpec): Bitmap? {
        val gen = currentGeneration
        val key = TileCacheKey(
            generation = gen,
            pageIndex = spec.pageIndex,
            scaleMilli = spec.scaleMilli,
            originXPx = spec.originXPx,
            originYPx = spec.originYPx,
            widthPx = spec.widthPx,
            heightPx = spec.heightPx,
        )

        synchronized(lock) {
            cache.get(key)?.let { return it }
            if (!inFlight.containsKey(key)) {
                val job = scope.launch {
                    rasterizeAndCache(key, spec)
                }
                inFlight[key] = job
            }
        }
        return null
    }

    /**
     * Returns any cached tiles for [pageIndex] in the active generation (used as fallback during
     * zoom transitions while exact-scale tiles finish rasterizing).
     */
    fun cachedFallbackTilesForPage(pageIndex: Int, excludeScaleMilli: Int): List<Pair<TileCacheKey, Bitmap>> {
        val gen = currentGeneration
        synchronized(lock) {
            return cache.snapshotValues()
                .filter { (k, _) ->
                    k.generation == gen && k.pageIndex == pageIndex && k.scaleMilli != excludeScaleMilli
                }
        }
    }

    /**
     * Invalidates all cached tiles and cancels pending tile jobs (e.g. after document edit,
     * view-mode change, or dark-canvas toggle).
     */
    fun invalidate() {
        val jobsToCancel: List<Job>
        synchronized(lock) {
            currentGeneration += 1L
            jobsToCancel = inFlight.values.toList()
            inFlight.clear()
            cache.clear()
        }
        jobsToCancel.forEach { it.cancel() }
        _tileTick.value += 1L
    }

    /**
     * Handles Android memory pressure callbacks by trimming both the local [Bitmap] LRU cache
     * and the Rust-side CPU tile cache.
     */
    fun onTrimMemory(level: Int) {
        val targetBytes: Long
        synchronized(lock) {
            targetBytes = TilePlanner.targetBytesForTrimLevel(
                level = level,
                currentBytes = cache.currentBytes,
                maxBudgetBytes = cache.maxBytes,
            )
            cache.trimToBytes(targetBytes)
        }
        _tileTick.value += 1L
        scope.launch {
            runCatching { doc.trimTileCache(targetBytes.toULong()) }
        }
    }

    fun close() {
        val jobsToCancel: List<Job>
        synchronized(lock) {
            jobsToCancel = inFlight.values.toList()
            inFlight.clear()
            cache.clear()
        }
        jobsToCancel.forEach { it.cancel() }
        scope.cancel()
    }

    private fun rasterizeAndCache(key: TileCacheKey, spec: TileSpec) {
        try {
            if (key.generation != currentGeneration) return
            val request = AndroidTileRequest(
                pageIndex = spec.pageIndex.toUInt(),
                scaleFactor = spec.scaleFactor,
                originXPx = spec.originXPx.toUInt(),
                originYPx = spec.originYPx.toUInt(),
                widthPx = spec.widthPx.toUInt(),
                heightPx = spec.heightPx.toUInt(),
            )
            val result = doc.renderTileRgba(request)
            val w = result.widthPx.toInt()
            val h = result.heightPx.toInt()
            if (w <= 0 || h <= 0) return

            val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            val blitted = NativeTileBlitter.nativeBlitRgbaToBitmap(bitmap, result.pixels, w, h)
            if (!blitted) return

            synchronized(lock) {
                if (key.generation == currentGeneration) {
                    cache.put(key, bitmap, bitmap.allocationByteCount.toLong())
                    _tileTick.value += 1L
                }
            }
        } catch (_: Throwable) {
            // Document may have changed pages or been closed while tile was queued.
        } finally {
            synchronized(lock) {
                inFlight.remove(key)
            }
        }
    }
}
