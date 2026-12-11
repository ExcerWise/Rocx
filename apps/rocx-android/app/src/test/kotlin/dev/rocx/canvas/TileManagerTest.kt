package dev.rocx.canvas

import android.content.ComponentCallbacks2
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TileManagerTest {
    @Test
    fun lruBookkeeperEvictsOldestEntriesWhenBudgetExceeded() {
        val lru = TileLruBookkeeper<String, String>(maxBytes = 100L)

        assertTrue(lru.put("a", "valA", 40L).isEmpty())
        assertTrue(lru.put("b", "valB", 40L).isEmpty())
        assertEquals(80L, lru.currentBytes)

        // Touch "a" so "b" becomes least-recently-used.
        assertEquals("valA", lru.get("a"))

        val evicted = lru.put("c", "valC", 40L)
        assertEquals(listOf("b" to "valB"), evicted)
        assertEquals(80L, lru.currentBytes)
        assertNull(lru.get("b"))
        assertEquals("valA", lru.get("a"))
        assertEquals("valC", lru.get("c"))
    }

    @Test
    fun lruBookkeeperRejectsOversizedSingleEntrySafely() {
        val lru = TileLruBookkeeper<String, String>(maxBytes = 64L)
        lru.put("a", "valA", 32L)

        val evicted = lru.put("huge", "valHuge", 128L)
        assertTrue(evicted.isEmpty())
        assertFalse(lru.containsKey("huge"))
        assertEquals(32L, lru.currentBytes)
    }

    @Test
    fun trimMemoryTargetsZeroOnCriticalAndUiHiddenAndFiftyPercentOnModerate() {
        val maxBudget = 64L * 1024L * 1024L
        val current = 40L * 1024L * 1024L

        assertEquals(
            0L,
            TilePlanner.targetBytesForTrimLevel(
                ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL,
                current,
                maxBudget,
            ),
        )
        assertEquals(
            0L,
            TilePlanner.targetBytesForTrimLevel(
                ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN,
                current,
                maxBudget,
            ),
        )
        assertEquals(
            0L,
            TilePlanner.targetBytesForTrimLevel(
                ComponentCallbacks2.TRIM_MEMORY_COMPLETE,
                current,
                maxBudget,
            ),
        )

        val moderateTarget = TilePlanner.targetBytesForTrimLevel(
            ComponentCallbacks2.TRIM_MEMORY_MODERATE,
            current,
            maxBudget,
        )
        assertEquals(current / 2L, moderateTarget)

        val lru = TileLruBookkeeper<Int, ByteArray>(maxBytes = 1000L)
        repeat(4) { idx -> lru.put(idx, ByteArray(200), 200L) }
        val target = TilePlanner.targetBytesForTrimLevel(
            ComponentCallbacks2.TRIM_MEMORY_MODERATE,
            lru.currentBytes,
            lru.maxBytes,
        )
        val evicted = lru.trimToBytes(target)
        assertEquals(2, evicted.size)
        assertEquals(400L, lru.currentBytes)
    }

    @Test
    fun computeVisibleTilesCoversClippedEdgesAndRejectsEmptyOrInvalidBounds() {
        // 612pt x 792pt at scale 1.0 -> 612x792 px with 512px tile size (2x2 grid)
        val allTiles = TilePlanner.computeVisibleTiles(
            pageIndex = 0,
            pageWidthPt = 612.0,
            pageHeightPt = 792.0,
            scaleFactor = 1.0,
            visLeftPx = -50,
            visTopPx = -20,
            visRightPx = 1000,
            visBottomPx = 1000,
        )
        assertEquals(4, allTiles.size)
        assertEquals(512, allTiles[0].widthPx)
        assertEquals(512, allTiles[0].heightPx)
        assertEquals(100, allTiles[1].widthPx)
        assertEquals(512, allTiles[1].heightPx)
        assertEquals(512, allTiles[2].widthPx)
        assertEquals(280, allTiles[2].heightPx)
        assertEquals(100, allTiles[3].widthPx)
        assertEquals(280, allTiles[3].heightPx)

        // Sub-region intersecting only bottom-right tile
        val bottomRightOnly = TilePlanner.computeVisibleTiles(
            pageIndex = 0,
            pageWidthPt = 612.0,
            pageHeightPt = 792.0,
            scaleFactor = 1.0,
            visLeftPx = 520,
            visTopPx = 600,
            visRightPx = 612,
            visBottomPx = 792,
        )
        assertEquals(1, bottomRightOnly.size)
        assertEquals(512, bottomRightOnly[0].originXPx)
        assertEquals(512, bottomRightOnly[0].originYPx)

        // Out-of-bounds viewport yields empty
        assertTrue(
            TilePlanner.computeVisibleTiles(
                pageIndex = 0,
                pageWidthPt = 612.0,
                pageHeightPt = 792.0,
                scaleFactor = 1.0,
                visLeftPx = 700,
                visTopPx = 0,
                visRightPx = 900,
                visBottomPx = 500,
            ).isEmpty(),
        )
    }

    @Test
    fun quantizeScaleReducesResolutionForInteractivePreviewAndClampsRange() {
        val preview = TilePlanner.quantizeScale(rawScale = 2.0, isPreview = true)
        val settled = TilePlanner.quantizeScale(rawScale = 2.0, isPreview = false)
        assertTrue(preview < settled)
        assertEquals(2.0, settled, 0.001)

        assertEquals(
            TilePlanner.MAX_SCALE_FACTOR,
            TilePlanner.quantizeScale(rawScale = 20.0, isPreview = false),
            0.001,
        )
        assertEquals(
            TilePlanner.MIN_SCALE_FACTOR,
            TilePlanner.quantizeScale(rawScale = 0.01, isPreview = false),
            0.001,
        )
    }
}
