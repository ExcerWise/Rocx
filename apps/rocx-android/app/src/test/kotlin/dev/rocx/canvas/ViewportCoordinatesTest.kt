package dev.rocx.canvas

import androidx.compose.ui.geometry.Offset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.rocx_android.AndroidPageMetrics

class ViewportCoordinatesTest {

    private fun twoPageSpreadLayout(): DocumentCanvasLayout {
        val pages = listOf(
            AndroidPageMetrics(pageIndex = 0u, widthPt = 600.0, heightPt = 800.0),
            AndroidPageMetrics(pageIndex = 1u, widthPt = 600.0, heightPt = 800.0),
            AndroidPageMetrics(pageIndex = 2u, widthPt = 600.0, heightPt = 800.0),
        )
        return DocumentViewportLayout.computeLayout(
            metrics = pages,
            pxPerPt = 2.0f,
            viewportWidthPx = 2800,
            paddingPx = 40f,
            pageGapPx = 30f,
            spreadGapPx = 20f,
            spreadMode = true,
            viewMode = "print_layout",
        )
    }

    @Test
    fun pageToScreenAndScreenToPageRoundTripAcrossScrollAndZoom() {
        val layout = twoPageSpreadLayout()
        assertEquals(3, layout.pages.size)

        val page1 = layout.pages[1]
        val scrollX = 120f
        val scrollY = 80f

        val screenOrigin = DocumentViewportLayout.pageScreenOrigin(layout, scrollX, scrollY, pageIndex = 1)
        assertNotNull(screenOrigin)
        assertEquals(page1.leftPx - scrollX, screenOrigin!!.x, 0.01f)
        assertEquals(page1.topPx - scrollY, screenOrigin.y, 0.01f)

        val screenPt = DocumentViewportLayout.pageToScreenOffset(
            layout = layout,
            scrollX = scrollX,
            scrollY = scrollY,
            pageIndex = 1,
            xPt = 72.0,
            yPt = 144.0,
        )
        assertNotNull(screenPt)
        assertEquals(page1.leftPx + 144f - scrollX, screenPt!!.x, 0.01f)
        assertEquals(page1.topPx + 288f - scrollY, screenPt.y, 0.01f)

        val hit = DocumentViewportLayout.screenToPagePoint(
            layout = layout,
            scrollX = scrollX,
            scrollY = scrollY,
            screenX = screenPt.x,
            screenY = screenPt.y,
            clampToNearestPage = false,
        )
        assertNotNull(hit)
        assertEquals(1, hit!!.pageIndex)
        assertEquals(72.0, hit.xPt, 0.01)
        assertEquals(144.0, hit.yPt, 0.01)

        assertTrue(DocumentViewportLayout.isPointOverPage(layout, scrollX, scrollY, screenPt.x, screenPt.y))
        assertFalse(DocumentViewportLayout.isPointOverPage(layout, scrollX, scrollY, -500f, -500f))
    }

    @Test
    fun screenToPageClampsToNearestPageWhenDraggingOutsideMargins() {
        val layout = twoPageSpreadLayout()
        val page2 = layout.pages[2]

        // Direct hit outside page returns null when clamping is disabled.
        assertNull(
            DocumentViewportLayout.screenToPagePoint(
                layout = layout,
                scrollX = 0f,
                scrollY = 0f,
                screenX = page2.leftPx - 30f,
                screenY = page2.topPx + page2.heightPx + 50f,
                clampToNearestPage = false,
            ),
        )

        // Clamped hit snaps to page 2 corners.
        val clamped = DocumentViewportLayout.screenToPagePoint(
            layout = layout,
            scrollX = 0f,
            scrollY = 0f,
            screenX = page2.leftPx - 30f,
            screenY = page2.topPx + page2.heightPx + 50f,
            clampToNearestPage = true,
        )
        assertNotNull(clamped)
        assertEquals(2, clamped!!.pageIndex)
        assertEquals(0.0, clamped.xPt, 0.001)
        assertEquals(800.0, clamped.yPt, 0.001)

        assertNull(DocumentViewportLayout.pageToScreenOffset(layout, 0f, 0f, pageIndex = 99, xPt = 0.0, yPt = 0.0))
        assertNull(DocumentViewportLayout.pageToScreenOffset(layout, 0f, 0f, pageIndex = 0, xPt = Double.NaN, yPt = 0.0))
    }

    @Test
    fun firstVisiblePageScrollToPageAndEnsureRectVisibleWorkAccurately() {
        val pages = (0..2).map {
            AndroidPageMetrics(pageIndex = it.toUInt(), widthPt = 600.0, heightPt = 800.0)
        }
        val layout = DocumentViewportLayout.computeLayout(
            metrics = pages,
            pxPerPt = 1.0f,
            viewportWidthPx = 800,
            paddingPx = 20f,
            pageGapPx = 20f,
            spreadGapPx = 16f,
            spreadMode = false,
            viewMode = "print_layout",
        )

        assertEquals(0, DocumentViewportLayout.firstVisiblePageIndex(layout, scrollY = 0f, viewportHeightPx = 600))
        assertEquals(1, DocumentViewportLayout.firstVisiblePageIndex(layout, scrollY = 850f, viewportHeightPx = 600))
        assertEquals(2, DocumentViewportLayout.firstVisiblePageIndex(layout, scrollY = 1700f, viewportHeightPx = 600))

        val maxScrollY = (layout.contentHeightPx - 600f).coerceAtLeast(0f)
        val scrollTarget = DocumentViewportLayout.scrollOffsetForPage(layout, pageIndex = 2, yPt = 100.0, maxScrollY = maxScrollY)
        assertNotNull(scrollTarget)
        assertEquals((layout.pages[2].topPx + 100f - 16f).coerceIn(0f, maxScrollY), scrollTarget!!, 0.01f)

        // Already visible caret returns null (no jump).
        assertNull(
            DocumentViewportLayout.ensureRectVisibleScroll(
                layout = layout,
                scrollX = 0f,
                scrollY = 0f,
                viewportWidthPx = 800,
                viewportHeightPx = 600,
                pageIndex = 0,
                xPt = 120.0,
                yPt = 120.0,
                heightPt = 14.0,
            ),
        )

        // Caret below viewport scrolls down cleanly.
        val scrolled = DocumentViewportLayout.ensureRectVisibleScroll(
            layout = layout,
            scrollX = 0f,
            scrollY = 0f,
            viewportWidthPx = 800,
            viewportHeightPx = 600,
            pageIndex = 1,
            xPt = 120.0,
            yPt = 400.0,
            heightPt = 16.0,
        )
        assertNotNull(scrolled)
        assertTrue(scrolled!!.y > 500f)
    }

    @Test
    fun tapSequenceTrackerCountsSingleDoubleTripleAndResetsOnTimeoutOrDistance() {
        val tracker = TapSequenceTracker(timeoutMs = 300L, maxDistancePx = 24f)

        assertEquals(1, tracker.registerTap(uptimeMs = 1000L, xPx = 100f, yPx = 200f))
        assertEquals(2, tracker.registerTap(uptimeMs = 1150L, xPx = 105f, yPx = 203f))
        assertEquals(3, tracker.registerTap(uptimeMs = 1280L, xPx = 108f, yPx = 204f))
        // Wraps back to 1 on 4th tap
        assertEquals(1, tracker.registerTap(uptimeMs = 1400L, xPx = 108f, yPx = 204f))

        // Exceeds timeout -> resets to 1
        assertEquals(1, tracker.registerTap(uptimeMs = 2000L, xPx = 108f, yPx = 204f))

        // Exceeds distance slop -> resets to 1
        assertEquals(1, tracker.registerTap(uptimeMs = 2100L, xPx = 200f, yPx = 204f))

        // Explicit reset
        assertEquals(2, tracker.registerTap(uptimeMs = 2200L, xPx = 200f, yPx = 204f))
        tracker.reset()
        assertEquals(1, tracker.registerTap(uptimeMs = 2250L, xPx = 200f, yPx = 204f))
    }
}
