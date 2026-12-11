package dev.rocx.canvas

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.exponentialDecay
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.PointerIcon
import androidx.compose.ui.input.pointer.pointerHoverIcon
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.rocx_android.AndroidPageMetrics
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Positioned page rectangle in virtual canvas space (pixels) for single-page or 2-up spread layouts.
 */
data class LaidOutPageRect(
    val pageIndex: Int,
    val widthPt: Double,
    val heightPt: Double,
    val leftPx: Float,
    val topPx: Float,
    val widthPx: Float,
    val heightPx: Float,
)

/**
 * Complete virtual canvas geometry for all pages and current viewport bounds.
 */
data class DocumentCanvasLayout(
    val pages: List<LaidOutPageRect>,
    val contentWidthPx: Float,
    val contentHeightPx: Float,
    val pxPerPt: Float,
)

/**
 * Resolved page-relative hit coordinates in typographic points.
 */
data class PageHitPoint(
    val pageIndex: Int,
    val xPt: Double,
    val yPt: Double,
)

/**
 * Pure helper computing single-column or 2-up spread page rectangles in virtual pixel space,
 * plus bidirectional page-point <-> screen-pixel coordinate transformations shared by
 * [DocumentViewport], `SelectionOverlay`, and `DocumentAccessibilityDelegate`.
 */
object DocumentViewportLayout {
    const val MIN_ZOOM: Double = 0.20
    const val MAX_ZOOM: Double = 6.0

    fun isSpreadSupported(viewMode: String): Boolean =
        viewMode == "print_layout" || viewMode == "print_preview" || viewMode == "read_mode"

    fun computeLayout(
        metrics: List<AndroidPageMetrics>,
        pxPerPt: Float,
        viewportWidthPx: Int,
        paddingPx: Float,
        pageGapPx: Float,
        spreadGapPx: Float,
        spreadMode: Boolean,
        viewMode: String,
    ): DocumentCanvasLayout {
        if (metrics.isEmpty() || pxPerPt <= 0f) {
            return DocumentCanvasLayout(
                pages = emptyList(),
                contentWidthPx = viewportWidthPx.toFloat(),
                contentHeightPx = 0f,
                pxPerPt = pxPerPt,
            )
        }

        val useSpread = spreadMode && isSpreadSupported(viewMode) && metrics.size > 1
        val rawRows = mutableListOf<List<AndroidPageMetrics>>()
        if (useSpread) {
            var i = 0
            while (i < metrics.size) {
                if (i + 1 < metrics.size) {
                    rawRows += listOf(metrics[i], metrics[i + 1])
                    i += 2
                } else {
                    rawRows += listOf(metrics[i])
                    i += 1
                }
            }
        } else {
            metrics.forEach { rawRows += listOf(it) }
        }

        var maxRowWidthPx = 0f
        rawRows.forEach { row ->
            val w = row.sumOf { it.widthPt }.toFloat() * pxPerPt +
                if (row.size > 1) spreadGapPx * (row.size - 1) else 0f
            if (w > maxRowWidthPx) maxRowWidthPx = w
        }

        val contentWidthPx = max(viewportWidthPx.toFloat(), maxRowWidthPx + paddingPx * 2f)
        val placed = ArrayList<LaidOutPageRect>(metrics.size)
        var cursorY = paddingPx

        rawRows.forEach { row ->
            val rowWidthPx = row.sumOf { it.widthPt }.toFloat() * pxPerPt +
                if (row.size > 1) spreadGapPx * (row.size - 1) else 0f
            var cursorX = max(paddingPx, (contentWidthPx - rowWidthPx) / 2f)
            var rowMaxHeightPx = 0f
            row.forEach { page ->
                val pageW = (page.widthPt.toFloat() * pxPerPt).coerceAtLeast(1f)
                val pageH = (page.heightPt.toFloat() * pxPerPt).coerceAtLeast(1f)
                placed += LaidOutPageRect(
                    pageIndex = page.pageIndex.toInt(),
                    widthPt = page.widthPt,
                    heightPt = page.heightPt,
                    leftPx = cursorX,
                    topPx = cursorY,
                    widthPx = pageW,
                    heightPx = pageH,
                )
                cursorX += pageW + spreadGapPx
                if (pageH > rowMaxHeightPx) rowMaxHeightPx = pageH
            }
            cursorY += rowMaxHeightPx + pageGapPx
        }

        val totalHeight = (cursorY - pageGapPx + paddingPx).coerceAtLeast(0f)
        return DocumentCanvasLayout(
            pages = placed,
            contentWidthPx = contentWidthPx,
            contentHeightPx = totalHeight,
            pxPerPt = pxPerPt,
        )
    }

    /**
     * Returns the viewport-relative screen pixel origin `(left, top)` of [pageIndex], or `null`
     * if [pageIndex] is not present in [layout].
     */
    fun pageScreenOrigin(
        layout: DocumentCanvasLayout,
        scrollX: Float,
        scrollY: Float,
        pageIndex: Int,
    ): Offset? {
        val page = layout.pages.firstOrNull { it.pageIndex == pageIndex } ?: return null
        return Offset(page.leftPx - scrollX, page.topPx - scrollY)
    }

    /**
     * Converts page-point coordinates `(xPt, yPt)` on [pageIndex] into viewport-relative screen
     * pixel coordinates, or `null` if [pageIndex] is missing or scale is invalid.
     */
    fun pageToScreenOffset(
        layout: DocumentCanvasLayout,
        scrollX: Float,
        scrollY: Float,
        pageIndex: Int,
        xPt: Double,
        yPt: Double,
    ): Offset? {
        if (layout.pxPerPt <= 0f || !xPt.isFinite() || !yPt.isFinite()) return null
        val page = layout.pages.firstOrNull { it.pageIndex == pageIndex } ?: return null
        return Offset(
            x = page.leftPx + (xPt.toFloat() * layout.pxPerPt) - scrollX,
            y = page.topPx + (yPt.toFloat() * layout.pxPerPt) - scrollY,
        )
    }

    /**
     * Converts viewport-relative screen pixel coordinates `(screenX, screenY)` into a
     * [PageHitPoint]. When [clampToNearestPage] is `true` (e.g. while dragging selection handles),
     * coordinates outside page borders snap to the nearest page and clamp within its bounds.
     */
    fun screenToPagePoint(
        layout: DocumentCanvasLayout,
        scrollX: Float,
        scrollY: Float,
        screenX: Float,
        screenY: Float,
        clampToNearestPage: Boolean = false,
    ): PageHitPoint? {
        if (layout.pages.isEmpty() || layout.pxPerPt <= 0f) return null
        if (!screenX.isFinite() || !screenY.isFinite()) return null

        val docX = screenX + scrollX
        val docY = screenY + scrollY

        val direct = layout.pages.firstOrNull { page ->
            docX >= page.leftPx &&
                docX <= page.leftPx + page.widthPx &&
                docY >= page.topPx &&
                docY <= page.topPx + page.heightPx
        }
        if (direct != null) {
            val xPt = ((docX - direct.leftPx) / layout.pxPerPt).toDouble().coerceIn(0.0, direct.widthPt)
            val yPt = ((docY - direct.topPx) / layout.pxPerPt).toDouble().coerceIn(0.0, direct.heightPt)
            return PageHitPoint(direct.pageIndex, xPt, yPt)
        }

        if (!clampToNearestPage) return null

        var bestPage: LaidOutPageRect? = null
        var bestDistSq = Float.MAX_VALUE
        for (page in layout.pages) {
            val clampedX = docX.coerceIn(page.leftPx, page.leftPx + page.widthPx)
            val clampedY = docY.coerceIn(page.topPx, page.topPx + page.heightPx)
            val dx = docX - clampedX
            val dy = docY - clampedY
            val distSq = dx * dx + dy * dy
            if (distSq < bestDistSq) {
                bestDistSq = distSq
                bestPage = page
            }
        }
        val target = bestPage ?: return null
        val xPt = ((docX - target.leftPx) / layout.pxPerPt).toDouble().coerceIn(0.0, target.widthPt)
        val yPt = ((docY - target.topPx) / layout.pxPerPt).toDouble().coerceIn(0.0, target.heightPt)
        return PageHitPoint(target.pageIndex, xPt, yPt)
    }

    /**
     * Returns `true` when `(screenX, screenY)` lies inside any laid-out page rectangle.
     */
    fun isPointOverPage(
        layout: DocumentCanvasLayout,
        scrollX: Float,
        scrollY: Float,
        screenX: Float,
        screenY: Float,
    ): Boolean = screenToPagePoint(layout, scrollX, scrollY, screenX, screenY, clampToNearestPage = false) != null

    /**
     * Returns the zero-based page index closest to the upper-third focal band of the viewport.
     */
    fun firstVisiblePageIndex(
        layout: DocumentCanvasLayout,
        scrollY: Float,
        viewportHeightPx: Int,
    ): Int {
        if (layout.pages.isEmpty()) return 0
        val focalY = scrollY + (viewportHeightPx.coerceAtLeast(1) * 0.35f)
        val direct = layout.pages.firstOrNull { page ->
            focalY >= page.topPx && focalY <= page.topPx + page.heightPx
        }
        if (direct != null) return direct.pageIndex

        var bestPage = layout.pages.first()
        var bestDist = Float.MAX_VALUE
        for (page in layout.pages) {
            val center = page.topPx + page.heightPx * 0.5f
            val dist = kotlin.math.abs(focalY - center)
            if (dist < bestDist) {
                bestDist = dist
                bestPage = page
            }
        }
        return bestPage.pageIndex
    }

    /**
     * Computes a clamped `scrollY` bringing `(pageIndex, yPt)` near the top of the viewport.
     */
    fun scrollOffsetForPage(
        layout: DocumentCanvasLayout,
        pageIndex: Int,
        yPt: Double = 0.0,
        maxScrollY: Float,
        topMarginPx: Float = 16f,
    ): Float? {
        val page = layout.pages.firstOrNull { it.pageIndex == pageIndex } ?: return null
        val targetY = page.topPx + (yPt.toFloat().coerceAtLeast(0f) * layout.pxPerPt) - topMarginPx
        return targetY.coerceIn(0f, maxScrollY.coerceAtLeast(0f))
    }

    /**
     * Computes updated `(scrollX, scrollY)` if the target rectangle on [pageIndex] lies outside
     * the visible viewport, or `null` if it is already visible.
     */
    fun ensureRectVisibleScroll(
        layout: DocumentCanvasLayout,
        scrollX: Float,
        scrollY: Float,
        viewportWidthPx: Int,
        viewportHeightPx: Int,
        pageIndex: Int,
        xPt: Double,
        yPt: Double,
        heightPt: Double,
        marginPx: Float = 32f,
    ): Offset? {
        if (viewportWidthPx <= 0 || viewportHeightPx <= 0 || layout.pxPerPt <= 0f) return null
        val page = layout.pages.firstOrNull { it.pageIndex == pageIndex } ?: return null
        val docX = page.leftPx + xPt.toFloat() * layout.pxPerPt
        val docTop = page.topPx + yPt.toFloat() * layout.pxPerPt
        val docBottom = docTop + (heightPt.toFloat() * layout.pxPerPt).coerceAtLeast(8f)

        val maxScrollX = max(0f, layout.contentWidthPx - viewportWidthPx.toFloat())
        val maxScrollY = max(0f, layout.contentHeightPx - viewportHeightPx.toFloat())

        var nextX = scrollX
        if (docX < scrollX + marginPx) {
            nextX = (docX - marginPx).coerceIn(0f, maxScrollX)
        } else if (docX > scrollX + viewportWidthPx - marginPx) {
            nextX = (docX - viewportWidthPx + marginPx).coerceIn(0f, maxScrollX)
        }

        var nextY = scrollY
        if (docTop < scrollY + marginPx) {
            nextY = (docTop - marginPx).coerceIn(0f, maxScrollY)
        } else if (docBottom > scrollY + viewportHeightPx - marginPx) {
            nextY = (docBottom - viewportHeightPx + marginPx).coerceIn(0f, maxScrollY)
        }

        return if (nextX != scrollX || nextY != scrollY) Offset(nextX, nextY) else null
    }
}

/**
 * Mutable viewport geometry and scroll state shared between [DocumentViewport], `SelectionOverlay`,
 * `DocumentAccessibilityDelegate`, and `StatusBar`.
 */
@Stable
class DocumentViewportState {
    var canvasWidthPx by mutableIntStateOf(0)
        internal set
    var canvasHeightPx by mutableIntStateOf(0)
        internal set
    var scrollX by mutableFloatStateOf(0f)
        internal set
    var scrollY by mutableFloatStateOf(0f)
        internal set
    var layout by mutableStateOf(DocumentCanvasLayout(emptyList(), 0f, 0f, 1f))
        internal set
    var isInteractivePinch by mutableStateOf(false)
        internal set

    val maxScrollX: Float
        get() = max(0f, layout.contentWidthPx - canvasWidthPx.toFloat())

    val maxScrollY: Float
        get() = max(0f, layout.contentHeightPx - canvasHeightPx.toFloat())

    fun clampScroll() {
        scrollX = scrollX.coerceIn(0f, maxScrollX)
        scrollY = scrollY.coerceIn(0f, maxScrollY)
    }

    fun pageScreenOrigin(pageIndex: Int): Offset? =
        DocumentViewportLayout.pageScreenOrigin(layout, scrollX, scrollY, pageIndex)

    fun pageToScreenOffset(pageIndex: Int, xPt: Double, yPt: Double): Offset? =
        DocumentViewportLayout.pageToScreenOffset(layout, scrollX, scrollY, pageIndex, xPt, yPt)

    fun screenToPagePoint(
        screenX: Float,
        screenY: Float,
        clampToNearestPage: Boolean = false,
    ): PageHitPoint? =
        DocumentViewportLayout.screenToPagePoint(
            layout = layout,
            scrollX = scrollX,
            scrollY = scrollY,
            screenX = screenX,
            screenY = screenY,
            clampToNearestPage = clampToNearestPage,
        )

    fun isPointOverPage(screenX: Float, screenY: Float): Boolean =
        DocumentViewportLayout.isPointOverPage(layout, scrollX, scrollY, screenX, screenY)

    fun visiblePageIndex(): Int =
        DocumentViewportLayout.firstVisiblePageIndex(layout, scrollY, canvasHeightPx)

    fun scrollToPage(pageIndex: Int, yPt: Double = 0.0) {
        val target = DocumentViewportLayout.scrollOffsetForPage(
            layout = layout,
            pageIndex = pageIndex,
            yPt = yPt,
            maxScrollY = maxScrollY,
        ) ?: return
        scrollY = target
    }

    fun ensureCaretVisible(pageIndex: Int, xPt: Double, yPt: Double, heightPt: Double) {
        val updated = DocumentViewportLayout.ensureRectVisibleScroll(
            layout = layout,
            scrollX = scrollX,
            scrollY = scrollY,
            viewportWidthPx = canvasWidthPx,
            viewportHeightPx = canvasHeightPx,
            pageIndex = pageIndex,
            xPt = xPt,
            yPt = yPt,
            heightPt = heightPt,
        ) ?: return
        scrollX = updated.x
        scrollY = updated.y
    }
}

@Composable
fun rememberDocumentViewportState(): DocumentViewportState =
    remember { DocumentViewportState() }

/**
 * Interactive tiled document viewport with explicit non-overlapping horizontal and vertical
 * scrollbar tracks outside the canvas area, pinch-to-zoom preview/HiDPI refine, dark canvas,
 * and composable [underlay]/[overlay] layers sharing exact canvas bounds and coordinates.
 */
@Composable
fun DocumentViewport(
    pages: List<AndroidPageMetrics>,
    tileManager: TileManager,
    zoom: Double,
    viewMode: String,
    darkCanvas: Boolean,
    spreadMode: Boolean,
    onZoomChange: (Double) -> Unit,
    onZoomSettled: (Double) -> Unit,
    onWebViewportWidthPtChanged: (Double) -> Unit,
    onTapPage: (pageIndex: Int, xPt: Double, yPt: Double, tapCount: Int, extendSelection: Boolean) -> Unit,
    modifier: Modifier = Modifier,
    state: DocumentViewportState = rememberDocumentViewportState(),
    onContextMenuRequest: (pageIndex: Int, xPt: Double, yPt: Double, screenAnchorPx: Offset) -> Unit = { _, _, _, _ -> },
    underlay: @Composable BoxScope.(DocumentViewportState) -> Unit = {},
    overlay: @Composable BoxScope.(DocumentViewportState) -> Unit = {},
) {
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()
    val tileTick by tileManager.tileTick.collectAsState()

    var lastWebWidthPt by remember { mutableStateOf<Double?>(null) }
    var flingJob by remember { mutableStateOf<Job?>(null) }

    val basePxPerPt = density.density * (160f / 72f)
    val pxPerPt = basePxPerPt * zoom.toFloat()
    val paddingPx = with(density) { 24.dp.toPx() }
    val pageGapPx = with(density) { 20.dp.toPx() }
    val spreadGapPx = with(density) { 16.dp.toPx() }

    val layout = remember(pages, pxPerPt, state.canvasWidthPx, spreadMode, viewMode) {
        DocumentViewportLayout.computeLayout(
            metrics = pages,
            pxPerPt = pxPerPt,
            viewportWidthPx = state.canvasWidthPx,
            paddingPx = paddingPx,
            pageGapPx = pageGapPx,
            spreadGapPx = spreadGapPx,
            spreadMode = spreadMode,
            viewMode = viewMode,
        )
    }
    state.layout = layout

    val maxScrollX = state.maxScrollX
    val maxScrollY = state.maxScrollY

    LaunchedEffect(maxScrollX, maxScrollY) {
        state.clampScroll()
    }

    LaunchedEffect(viewMode, state.canvasWidthPx) {
        if (viewMode == "web_layout" && state.canvasWidthPx > 0) {
            val usablePx = (state.canvasWidthPx.toFloat() - paddingPx * 2f).coerceAtLeast(240f)
            val rawPt = (usablePx / basePxPerPt).toDouble()
            val quantizedPt = ((rawPt / 4.0).roundToInt() * 4.0).coerceIn(240.0, 4096.0)
            if (lastWebWidthPt != quantizedPt) {
                lastWebWidthPt = quantizedPt
                onWebViewportWidthPtChanged(quantizedPt)
            }
        }
    }

    val surroundColor = if (darkCanvas) Color(0xFF1A1C20) else Color(0xFFE5E7EB)
    val paperColor = if (darkCanvas) Color(0xFF282B30) else Color.White
    val shadowColor = if (darkCanvas) Color(0x55000000) else Color(0x26000000)
    val skeletonStripeColor = if (darkCanvas) Color(0xFF353941) else Color(0xFFF1F3F5)
    val trackBgColor = if (darkCanvas) Color(0xFF23262B) else Color(0xFFD6D9DF)
    val thumbColor = if (darkCanvas) Color(0xFF6B7280) else Color(0xFF8B93A1)

    val showHorizontalBar = maxScrollX > 1f
    val showVerticalBar = maxScrollY > 1f
    val scrollbarThickness = 14.dp

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(surroundColor),
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
        ) {
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .clipToBounds()
                    .onSizeChanged { size ->
                        state.canvasWidthPx = size.width
                        state.canvasHeightPx = size.height
                    },
            ) {
                underlay(state)

                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .pointerHoverIcon(PointerIcon.Text)
                        .viewportGestures(
                            onCancelFling = {
                                flingJob?.cancel()
                                flingJob = null
                            },
                            onPan = { delta ->
                                state.scrollX = (state.scrollX - delta.x).coerceIn(0f, state.maxScrollX)
                                state.scrollY = (state.scrollY - delta.y).coerceIn(0f, state.maxScrollY)
                            },
                            onFling = { velocity ->
                                flingJob?.cancel()
                                flingJob = scope.launch {
                                    val decay = exponentialDecay<Float>(frictionMultiplier = 1.6f)
                                    val animX = Animatable(state.scrollX)
                                    val animY = Animatable(state.scrollY)
                                    launch {
                                        animX.animateDecay(-velocity.x, decay) {
                                            state.scrollX = value.coerceIn(0f, state.maxScrollX)
                                        }
                                    }
                                    launch {
                                        animY.animateDecay(-velocity.y, decay) {
                                            state.scrollY = value.coerceIn(0f, state.maxScrollY)
                                        }
                                    }
                                }
                            },
                            onPinchStart = {
                                state.isInteractivePinch = true
                            },
                            onPinchZoom = { factor, centroid ->
                                val prevZoom = zoom
                                val nextZoom = (prevZoom * factor).coerceIn(
                                    DocumentViewportLayout.MIN_ZOOM,
                                    DocumentViewportLayout.MAX_ZOOM,
                                )
                                if (nextZoom != prevZoom) {
                                    val ratio = (nextZoom / prevZoom).toFloat()
                                    state.scrollX = ((state.scrollX + centroid.x) * ratio - centroid.x)
                                        .coerceIn(0f, max(0f, state.layout.contentWidthPx * ratio - state.canvasWidthPx))
                                    state.scrollY = ((state.scrollY + centroid.y) * ratio - centroid.y)
                                        .coerceIn(0f, max(0f, state.layout.contentHeightPx * ratio - state.canvasHeightPx))
                                    onZoomChange(nextZoom)
                                }
                            },
                            onPinchEnd = {
                                state.isInteractivePinch = false
                                onZoomSettled(zoom)
                            },
                            onWheelScroll = { delta ->
                                val stepPx = with(density) { 48.dp.toPx() }
                                state.scrollX = (state.scrollX + delta.x * stepPx).coerceIn(0f, state.maxScrollX)
                                state.scrollY = (state.scrollY + delta.y * stepPx).coerceIn(0f, state.maxScrollY)
                            },
                            onWheelZoom = { deltaY, pointer ->
                                val factor = if (deltaY < 0f) 1.1 else 0.9
                                val prevZoom = zoom
                                val nextZoom = (prevZoom * factor).coerceIn(
                                    DocumentViewportLayout.MIN_ZOOM,
                                    DocumentViewportLayout.MAX_ZOOM,
                                )
                                if (nextZoom != prevZoom) {
                                    val ratio = (nextZoom / prevZoom).toFloat()
                                    state.scrollX = ((state.scrollX + pointer.x) * ratio - pointer.x)
                                        .coerceIn(0f, max(0f, state.layout.contentWidthPx * ratio - state.canvasWidthPx))
                                    state.scrollY = ((state.scrollY + pointer.y) * ratio - pointer.y)
                                        .coerceIn(0f, max(0f, state.layout.contentHeightPx * ratio - state.canvasHeightPx))
                                    onZoomChange(nextZoom)
                                    onZoomSettled(nextZoom)
                                }
                            },
                            onTap = { pos, tapCount, extendSelection ->
                                val hit = state.screenToPagePoint(pos.x, pos.y, clampToNearestPage = false)
                                if (hit != null) {
                                    onTapPage(hit.pageIndex, hit.xPt, hit.yPt, tapCount, extendSelection)
                                }
                            },
                            onLongPress = { pos ->
                                val hit = state.screenToPagePoint(pos.x, pos.y, clampToNearestPage = true)
                                if (hit != null) {
                                    onContextMenuRequest(hit.pageIndex, hit.xPt, hit.yPt, pos)
                                }
                            },
                            onSecondaryClick = { pos ->
                                val hit = state.screenToPagePoint(pos.x, pos.y, clampToNearestPage = true)
                                if (hit != null) {
                                    onContextMenuRequest(hit.pageIndex, hit.xPt, hit.yPt, pos)
                                }
                            },
                        ),
                ) {
                    val targetScale = TilePlanner.quantizeScale(
                        rawScale = pxPerPt.toDouble(),
                        isPreview = state.isInteractivePinch,
                    )
                    val targetScaleMilli = TilePlanner.scaleToMilli(targetScale)
                    val shadowOffset = with(density) { 3.dp.toPx() }

                    Canvas(modifier = Modifier.fillMaxSize()) {
                        // Read tileTick inside DrawScope so tile completions trigger redraw without full tree recomposition.
                        @Suppress("UNUSED_VARIABLE")
                        val tick = tileTick

                        val viewLeft = state.scrollX
                        val viewTop = state.scrollY
                        val viewRight = state.scrollX + size.width
                        val viewBottom = state.scrollY + size.height

                        layout.pages.forEach { page ->
                            if (page.leftPx + page.widthPx < viewLeft ||
                                page.leftPx > viewRight ||
                                page.topPx + page.heightPx < viewTop ||
                                page.topPx > viewBottom
                            ) {
                                return@forEach
                            }

                            val screenLeft = page.leftPx - state.scrollX
                            val screenTop = page.topPx - state.scrollY

                            // Page drop shadow and clean paper skeleton
                            drawRoundRect(
                                color = shadowColor,
                                topLeft = Offset(screenLeft + shadowOffset, screenTop + shadowOffset),
                                size = Size(page.widthPx, page.heightPx),
                                cornerRadius = CornerRadius(4f, 4f),
                            )
                            drawRect(
                                color = paperColor,
                                topLeft = Offset(screenLeft, screenTop),
                                size = Size(page.widthPx, page.heightPx),
                            )

                            // Compute visible rectangle in scaled tile space
                            val ratioToTile = targetScale.toFloat() / pxPerPt
                            val visPageLeftPx = max(0f, viewLeft - page.leftPx) * ratioToTile
                            val visPageTopPx = max(0f, viewTop - page.topPx) * ratioToTile
                            val visPageRightPx = min(page.widthPx, viewRight - page.leftPx) * ratioToTile
                            val visPageBottomPx = min(page.heightPx, viewBottom - page.topPx) * ratioToTile

                            val specs = TilePlanner.computeVisibleTiles(
                                pageIndex = page.pageIndex,
                                pageWidthPt = page.widthPt,
                                pageHeightPt = page.heightPt,
                                scaleFactor = targetScale,
                                visLeftPx = visPageLeftPx.toInt(),
                                visTopPx = visPageTopPx.toInt(),
                                visRightPx = ceil(visPageRightPx).toInt(),
                                visBottomPx = ceil(visPageBottomPx).toInt(),
                            )

                            var anyMissing = false
                            val bitmaps = specs.map { spec ->
                                val bmp = tileManager.getOrRequestTile(spec)
                                if (bmp == null) anyMissing = true
                                spec to bmp
                            }

                            if (anyMissing) {
                                val fallbacks = tileManager.cachedFallbackTilesForPage(
                                    pageIndex = page.pageIndex,
                                    excludeScaleMilli = targetScaleMilli,
                                )
                                fallbacks.forEach { (fbKey, fbBitmap) ->
                                    val fbScale = fbKey.scaleMilli / 1000f
                                    val scaleToScreen = pxPerPt / fbScale
                                    val dstX = (screenLeft + fbKey.originXPx * scaleToScreen).roundToInt()
                                    val dstY = (screenTop + fbKey.originYPx * scaleToScreen).roundToInt()
                                    val dstW = ceil(fbKey.widthPx * scaleToScreen).toInt().coerceAtLeast(1)
                                    val dstH = ceil(fbKey.heightPx * scaleToScreen).toInt().coerceAtLeast(1)
                                    drawImage(
                                        image = fbBitmap.asImageBitmap(),
                                        dstOffset = IntOffset(dstX, dstY),
                                        dstSize = IntSize(dstW, dstH),
                                    )
                                }

                                if (fallbacks.isEmpty()) {
                                    // Subtle placeholder lines while first page tile rasterizes
                                    val barMargin = page.widthPx * 0.1f
                                    val barW = page.widthPx * 0.8f
                                    val barH = (page.heightPx * 0.012f).coerceIn(4f, 14f)
                                    for (idx in 0 until 6) {
                                        val y = screenTop + page.heightPx * (0.12f + idx * 0.06f)
                                        val w = if (idx == 5) barW * 0.55f else barW
                                        drawRoundRect(
                                            color = skeletonStripeColor,
                                            topLeft = Offset(screenLeft + barMargin, y),
                                            size = Size(w, barH),
                                            cornerRadius = CornerRadius(barH / 2f, barH / 2f),
                                        )
                                    }
                                }
                            }

                            val tileToScreen = pxPerPt / targetScale.toFloat()
                            bitmaps.forEach { (spec, bitmap) ->
                                if (bitmap != null) {
                                    val dstX = (screenLeft + spec.originXPx * tileToScreen).roundToInt()
                                    val dstY = (screenTop + spec.originYPx * tileToScreen).roundToInt()
                                    val dstW = ceil(spec.widthPx * tileToScreen).toInt().coerceAtLeast(1)
                                    val dstH = ceil(spec.heightPx * tileToScreen).toInt().coerceAtLeast(1)
                                    drawImage(
                                        image = bitmap.asImageBitmap(),
                                        dstOffset = IntOffset(dstX, dstY),
                                        dstSize = IntSize(dstW, dstH),
                                    )
                                }
                            }
                        }
                    }

                    if (pages.isEmpty()) {
                        Text(
                            text = "No pages laid out",
                            color = if (darkCanvas) Color(0xFFD1D5DB) else Color(0xFF4B5563),
                            fontSize = 14.sp,
                            lineHeight = 20.sp,
                            modifier = Modifier
                                .align(Alignment.Center)
                                .padding(16.dp),
                        )
                    }
                }

                overlay(state)
            }

            if (showVerticalBar) {
                ViewportScrollbarTrack(
                    isVertical = true,
                    viewportExtent = state.canvasHeightPx.toFloat(),
                    contentExtent = layout.contentHeightPx,
                    scrollOffset = state.scrollY,
                    trackColor = trackBgColor,
                    thumbColor = thumbColor,
                    onScrollDelta = { delta ->
                        state.scrollY = (state.scrollY + delta).coerceIn(0f, state.maxScrollY)
                    },
                    modifier = Modifier
                        .width(scrollbarThickness)
                        .fillMaxHeight(),
                )
            }
        }

        if (showHorizontalBar) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(scrollbarThickness),
            ) {
                ViewportScrollbarTrack(
                    isVertical = false,
                    viewportExtent = state.canvasWidthPx.toFloat(),
                    contentExtent = layout.contentWidthPx,
                    scrollOffset = state.scrollX,
                    trackColor = trackBgColor,
                    thumbColor = thumbColor,
                    onScrollDelta = { delta ->
                        state.scrollX = (state.scrollX + delta).coerceIn(0f, state.maxScrollX)
                    },
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight(),
                )
                if (showVerticalBar) {
                    Spacer(
                        modifier = Modifier
                            .size(scrollbarThickness)
                            .background(trackBgColor),
                    )
                }
            }
        }
    }
}

/**
 * Dedicated non-overlapping scrollbar track that sits outside the canvas or list viewport.
 */
@Composable
fun ViewportScrollbarTrack(
    isVertical: Boolean,
    viewportExtent: Float,
    contentExtent: Float,
    scrollOffset: Float,
    trackColor: Color,
    thumbColor: Color,
    onScrollDelta: (contentDeltaPx: Float) -> Unit,
    modifier: Modifier = Modifier,
) {
    val safeViewport = viewportExtent.coerceAtLeast(1f)
    val safeContent = contentExtent.coerceAtLeast(safeViewport)
    val maxScroll = (safeContent - safeViewport).coerceAtLeast(0f)

    Canvas(
        modifier = modifier
            .background(trackColor)
            .pointerInput(safeViewport, safeContent) {
                detectDragGestures { change, dragAmount ->
                    change.consume()
                    val trackSize = if (isVertical) size.height.toFloat() else size.width.toFloat()
                    val ratio = (safeViewport / safeContent).coerceIn(0.08f, 1f)
                    val thumbSize = (trackSize * ratio).coerceAtLeast(32f)
                    val movableTrack = (trackSize - thumbSize).coerceAtLeast(1f)
                    val deltaAxis = if (isVertical) dragAmount.y else dragAmount.x
                    onScrollDelta((deltaAxis / movableTrack) * maxScroll)
                }
            },
    ) {
        val trackSize = if (isVertical) size.height else size.width
        val ratio = (safeViewport / safeContent).coerceIn(0.08f, 1f)
        val thumbSize = (trackSize * ratio).coerceAtLeast(32f).coerceAtMost(trackSize)
        val movableTrack = (trackSize - thumbSize).coerceAtLeast(0f)
        val progress = if (maxScroll > 0f) (scrollOffset / maxScroll).coerceIn(0f, 1f) else 0f
        val thumbStart = movableTrack * progress
        val inset = 2.dp.toPx()

        if (isVertical) {
            drawRoundRect(
                color = thumbColor,
                topLeft = Offset(inset, thumbStart + inset),
                size = Size((size.width - inset * 2f).coerceAtLeast(2f), (thumbSize - inset * 2f).coerceAtLeast(8f)),
                cornerRadius = CornerRadius(6f, 6f),
            )
        } else {
            drawRoundRect(
                color = thumbColor,
                topLeft = Offset(thumbStart + inset, inset),
                size = Size((thumbSize - inset * 2f).coerceAtLeast(8f), (size.height - inset * 2f).coerceAtLeast(2f)),
                cornerRadius = CornerRadius(6f, 6f),
            )
        }
    }
}
