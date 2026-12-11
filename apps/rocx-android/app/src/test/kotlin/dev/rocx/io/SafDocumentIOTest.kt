package dev.rocx.io

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException

class SafDocumentIOTest {
    @Test
    fun infersAllThirteenFormatsFromExtensionAndMime() {
        val expected = listOf(
            Triple("report.docx", null, "docx"),
            Triple("template.dotx", null, "dotx"),
            Triple("legacy.doc", null, "doc"),
            Triple("writer.odt", null, "odt"),
            Triple("flat.fodt", null, "fodt"),
            Triple("notes.md", null, "markdown"),
            Triple("manual.pdf", null, "pdf"),
            Triple("memo.rtf", null, "rtf"),
            Triple("readme.txt", null, "txt"),
            Triple("page.html", null, "html"),
            Triple("book.epub", null, "epub"),
            Triple("old.wpd", null, "wpd"),
            Triple("korean.hwpx", null, "hwpx"),
        )
        expected.forEach { (name, mime, formatId) ->
            assertEquals("Failed for $name", formatId, SafFormatRegistry.inferFormatId(name, mime))
        }
        assertEquals(
            "docx",
            SafFormatRegistry.inferFormatId("folder/sub\\report.docx", null),
        )

        // Fallback to MIME type when displayName lacks an extension
        assertEquals(
            "docx",
            SafFormatRegistry.inferFormatId(
                "DocumentWithoutExtension",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
        )
        assertEquals(
            "hwpx",
            SafFormatRegistry.inferFormatId("Unnamed", "application/vnd.hancom.hwpx"),
        )
        assertEquals(
            "markdown",
            SafFormatRegistry.inferFormatId("Draft", "text/markdown; charset=utf-8"),
        )
        assertNull(SafFormatRegistry.inferFormatId("NoExt", "application/octet-stream"))
    }

    @Test
    fun mapsFormatIdToMimeExtensionAndEditability() {
        assertTrue(SafFormatRegistry.isNativelyEditableFormat("docx"))
        assertTrue(SafFormatRegistry.isNativelyEditableFormat("dotx"))
        assertTrue(SafFormatRegistry.isNativelyEditableFormat("markdown"))
        assertTrue(SafFormatRegistry.isNativelyEditableFormat("odt"))
        assertTrue(SafFormatRegistry.isNativelyEditableFormat("fodt"))
        assertTrue(SafFormatRegistry.isNativelyEditableFormat("hwpx"))

        assertFalse(SafFormatRegistry.isNativelyEditableFormat("pdf"))
        assertFalse(SafFormatRegistry.isNativelyEditableFormat("doc"))
        assertFalse(SafFormatRegistry.isNativelyEditableFormat("epub"))

        assertEquals("md", SafFormatRegistry.defaultExtensionForFormatId("markdown"))
        assertEquals("application/pdf", SafFormatRegistry.mimeTypeForFormatId("pdf"))
        assertEquals("proposal.pdf", SafFormatRegistry.ensureExtension("proposal.docx", "pdf"))
        assertEquals("proposal.docx", SafFormatRegistry.ensureExtension("proposal", "docx"))
    }

    @Test
    fun boundedReaderAllowsWithinLimitAndRejectsOverflow() {
        val payload = ByteArray(1024) { (it % 127).toByte() }
        val ok = SafFormatRegistry.readBoundedBytes(ByteArrayInputStream(payload), maxBytes = 1024L)
        assertArrayEquals(payload, ok)

        var threw = false
        try {
            SafFormatRegistry.readBoundedBytes(ByteArrayInputStream(payload), maxBytes = 1023L)
        } catch (_: IOException) {
            threw = true
        }
        assertTrue("Expected IOException when stream exceeds maxBytes", threw)
    }
}
