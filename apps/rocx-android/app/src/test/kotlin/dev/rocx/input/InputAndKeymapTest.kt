package dev.rocx.input

import android.view.KeyCharacterMap
import android.view.KeyEvent
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream

class InputAndKeymapTest {
    @Test
    fun imeRangeMathHandlesSurrogatesHangulAndClamping() {
        // "Hello 😀 world" -> emoji 😀 occupies UTF-16 indices 6..8
        val emojiText = "Hello \uD83D\uDE00 world"
        assertEquals(6, ImeRangeMath.snapToSurrogateBoundary(emojiText, 7, expandRight = false))
        assertEquals(8, ImeRangeMath.snapToSurrogateBoundary(emojiText, 7, expandRight = true))

        // Selection landing inside surrogate pair snaps outward safely
        assertEquals(6 to 8, ImeRangeMath.clampSafeSelection(emojiText, 7, 7))
        assertEquals(0 to emojiText.length, ImeRangeMath.clampSafeSelection(emojiText, -5, 999))

        // Slices before/after cursor never return a lone surrogate
        assertEquals("lo ", ImeRangeMath.sliceBeforeCursor(emojiText, selectionStart = 7, maxChars = 3))
        assertEquals("\uD83D\uDE00", ImeRangeMath.sliceBeforeCursor(emojiText, selectionStart = 8, maxChars = 1))
        assertEquals(" wo", ImeRangeMath.sliceAfterCursor(emojiText, selectionEnd = 7, maxChars = 3))
        assertEquals("!", ImeRangeMath.sliceAfterCursor("a!", selectionEnd = 1, maxChars = 10))

        // Code-point deletion counts surrogate pair as 1 code point = 2 UTF-16 units
        assertEquals(2, ImeRangeMath.codePointsToUtf16Before(emojiText, cursorUtf16 = 8, codePoints = 1))
        assertEquals(3, ImeRangeMath.codePointsToUtf16Before(emojiText, cursorUtf16 = 8, codePoints = 2))
        assertEquals(2, ImeRangeMath.codePointsToUtf16After(emojiText, cursorUtf16 = 6, codePoints = 1))

        // Hangul syllables and Jamo detection + composing replacement range
        val hangul = "한글 입력"
        assertTrue(ImeRangeMath.isHangulChar(hangul[0]))
        assertTrue(ImeRangeMath.isHangulChar('\u3131')) // Compatibility Jamo ㄱ
        assertFalse(ImeRangeMath.isHangulChar('A'))

        assertEquals(
            2 to 4,
            ImeRangeMath.resolveReplacementRange(
                selectionStart = 1,
                selectionEnd = 1,
                composingStart = 2,
                composingEnd = 4,
                paragraphLength = hangul.length,
            ),
        )
        assertEquals(
            1 to 3,
            ImeRangeMath.resolveReplacementRange(
                selectionStart = 3,
                selectionEnd = 1,
                composingStart = null,
                composingEnd = null,
                paragraphLength = hangul.length,
            ),
        )

        // Android InputConnection cursor positioning contract
        assertEquals(6, ImeRangeMath.computeCursorAfterEdit(2, insertedLength = 4, newCursorPosition = 1, totalLengthAfterEdit = 10))
        assertEquals(2, ImeRangeMath.computeCursorAfterEdit(2, insertedLength = 4, newCursorPosition = 0, totalLengthAfterEdit = 10))
        assertEquals(0, ImeRangeMath.computeCursorAfterEdit(1, insertedLength = 2, newCursorPosition = -5, totalLengthAfterEdit = 10))
        assertEquals(10, ImeRangeMath.computeCursorAfterEdit(5, insertedLength = 4, newCursorPosition = 5, totalLengthAfterEdit = 10))
        assertEquals(1 until 4, ImeRangeMath.clampRange(4, 1, 5))
        assertTrue(ImeRangeMath.clampRange(0, 5, 0).isEmpty())
    }

    @Test
    fun keyCodeMapperMapsShortcutsArrowsFKeysAndIgnoresModifierOnlyKeys() {
        assertEquals(
            MappedHardwareKey("b", ctrl = true, shift = false, alt = false, meta = false),
            KeyCodeMapper.map(KeyEvent.KEYCODE_B, KeyEvent.META_CTRL_ON),
        )
        assertEquals(
            MappedHardwareKey("k", ctrl = true, shift = true, alt = false, meta = false),
            KeyCodeMapper.map(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON),
        )
        assertEquals(
            MappedHardwareKey("o", ctrl = false, shift = true, alt = true, meta = false),
            KeyCodeMapper.map(KeyEvent.KEYCODE_O, KeyEvent.META_ALT_ON or KeyEvent.META_SHIFT_ON),
        )
        assertEquals(
            MappedHardwareKey("f9", ctrl = false, shift = false, alt = false, meta = false),
            KeyCodeMapper.map(KeyEvent.KEYCODE_F9, 0),
        )

        // Arrow & navigation keys
        assertEquals("left", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_DPAD_LEFT))
        assertEquals("right", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_DPAD_RIGHT))
        assertEquals("up", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_DPAD_UP))
        assertEquals("down", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_DPAD_DOWN))
        assertEquals("home", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_MOVE_HOME))
        assertEquals("end", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_MOVE_END))
        assertEquals("pageup", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_PAGE_UP))
        assertEquals("pagedown", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_PAGE_DOWN))
        assertEquals("enter", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_ENTER))
        assertEquals("tab", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_TAB))
        assertEquals("escape", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_ESCAPE))
        assertEquals("backspace", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_DEL))
        assertEquals("delete", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_FORWARD_DEL))
        assertEquals("=", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_EQUALS))
        assertEquals("-", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_MINUS))
        assertEquals("[", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_LEFT_BRACKET))
        assertEquals("]", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_RIGHT_BRACKET))
        assertEquals("5", KeyCodeMapper.mapKeyCode(KeyEvent.KEYCODE_NUMPAD_5))

        // Modifier-only keys must be ignored
        val modifierKeys = listOf(
            KeyEvent.KEYCODE_CTRL_LEFT,
            KeyEvent.KEYCODE_CTRL_RIGHT,
            KeyEvent.KEYCODE_SHIFT_LEFT,
            KeyEvent.KEYCODE_SHIFT_RIGHT,
            KeyEvent.KEYCODE_ALT_LEFT,
            KeyEvent.KEYCODE_ALT_RIGHT,
            KeyEvent.KEYCODE_META_LEFT,
            KeyEvent.KEYCODE_META_RIGHT,
            KeyEvent.KEYCODE_CAPS_LOCK,
        )
        modifierKeys.forEach { code ->
            assertTrue(KeyCodeMapper.isModifierOnlyKey(code))
            assertNull(KeyCodeMapper.map(code, KeyEvent.META_CTRL_ON))
        }

        assertTrue(KeyCodeMapper.isUiAction("ui.openFind"))
        assertTrue(KeyCodeMapper.isUiAction("ui.openSettings"))
        assertTrue(KeyCodeMapper.isUiAction("alt.keytips"))
        assertTrue(KeyCodeMapper.isUiAction("ime.cancel"))
        assertFalse(KeyCodeMapper.isUiAction("text.bold"))

        assertTrue(KeyCodeMapper.isNavigationOnlyCommand("edit.moveCaret"))
        assertTrue(KeyCodeMapper.isNavigationOnlyCommand("edit.selectAll"))
        assertFalse(KeyCodeMapper.isNavigationOnlyCommand("edit.insertText"))

        assertEquals("A", KeyCodeMapper.printableTextFromUnicode('A'.code))
        assertEquals("한", KeyCodeMapper.printableTextFromUnicode('한'.code))
        assertNull(KeyCodeMapper.printableTextFromUnicode(0))
        assertNull(KeyCodeMapper.printableTextFromUnicode('\n'.code))
        assertNull(KeyCodeMapper.printableTextFromUnicode(KeyCharacterMap.COMBINING_ACCENT or 0x0301))
    }

    @Test
    fun clipboardModeHelperNormalizesModesAndReadsBoundedImages() {
        assertEquals(ClipboardModeHelper.DEFAULT, ClipboardModeHelper.normalizePasteMode(null))
        assertEquals(ClipboardModeHelper.DEFAULT, ClipboardModeHelper.normalizePasteMode("unknown"))
        assertEquals(ClipboardModeHelper.KEEP_SOURCE, ClipboardModeHelper.normalizePasteMode("keep_source"))
        assertEquals(ClipboardModeHelper.KEEP_SOURCE, ClipboardModeHelper.normalizePasteMode("keepSourceFormatting"))
        assertEquals(ClipboardModeHelper.MERGE, ClipboardModeHelper.normalizePasteMode("merge-formatting"))
        assertEquals(ClipboardModeHelper.PLAIN_TEXT, ClipboardModeHelper.normalizePasteMode("plain_text"))
        assertEquals(ClipboardModeHelper.PLAIN_TEXT, ClipboardModeHelper.normalizePasteMode("keepTextOnly"))

        val htmlModes = ClipboardModeHelper.availablePasteModes(hasHtml = true, hasImage = false)
        assertEquals(
            listOf(ClipboardModeHelper.KEEP_SOURCE, ClipboardModeHelper.MERGE, ClipboardModeHelper.PLAIN_TEXT),
            htmlModes.map { it.modeId },
        )
        val imageModes = ClipboardModeHelper.availablePasteModes(hasHtml = false, hasImage = true)
        assertEquals(listOf(ClipboardModeHelper.DEFAULT), imageModes.map { it.modeId })

        val emptyData = ClipboardModeHelper.buildClipboardData()
        assertFalse(ClipboardModeHelper.hasPasteableContent(emptyData))
        assertTrue(
            ClipboardModeHelper.hasPasteableContent(
                ClipboardModeHelper.buildClipboardData(plainText = "Hello"),
            ),
        )

        val pngHeader = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00)
        assertTrue(ClipboardModeHelper.isPngHeader(pngHeader))
        assertFalse(ClipboardModeHelper.isPngHeader(byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte())))

        val payload = ByteArray(128) { it.toByte() }
        assertArrayEquals(
            payload,
            ClipboardModeHelper.readBoundedBytesOrNull(ByteArrayInputStream(payload), maxBytes = 128),
        )
        assertNull(
            ClipboardModeHelper.readBoundedBytesOrNull(ByteArrayInputStream(payload), maxBytes = 127),
        )
        assertNull(
            ClipboardModeHelper.readBoundedBytesOrNull(ByteArrayInputStream(ByteArray(0)), maxBytes = 128),
        )
    }

    @Test
    fun contextMenuSnapshotParserParsesFullAndMinimalPayloads() {
        val fullJson = """
            {
              "spellingWord": "teh",
              "suggestions": ["the", "tea"],
              "grammarIssue": {
                "category": "grammar",
                "ruleCode": "AGREEMENT_01",
                "message": "Subject \"dogs\" requires plural verb\nCheck agreement.",
                "paragraphId": 42,
                "utf16Start": 4,
                "utf16End": 8,
                "suggestions": ["run", "walk"]
              },
              "complianceIssue": {
                "ruleId": "SEC-10",
                "ruleTitle": "Clarity \u0026 Tone",
                "language": "en-US",
                "message": "Avoid passive phrasing",
                "sourceRef": "Section 2.1",
                "currentText": "was sent",
                "suggestions": ["sent"]
              },
              "synonymWord": "quick",
              "synonyms": ["fast", "swift", "rapid"],
              "inTable": true,
              "hasSelection": true,
              "hasDrawing": false,
              "hasHyperlink": true,
              "hyperlinkId": 7,
              "canUndo": true,
              "canRedo": false,
              "canAddComment": true,
              "activeRevisionGroupId": 99,
              "canAcceptChange": true,
              "canRejectChange": true,
              "activeCommentId": 15,
              "activeCommentIsCurrentUser": true,
              "canEditComment": true,
              "canRemoveComment": true
            }
        """.trimIndent()

        val parsed = ContextMenuSnapshotParser.parse(fullJson)
        assertEquals("teh", parsed.spellingWord)
        assertEquals(listOf("the", "tea"), parsed.suggestions)

        val grammar = parsed.grammarIssue
        assertNotNull(grammar)
        assertEquals("grammar", grammar!!.category)
        assertEquals("AGREEMENT_01", grammar.ruleCode)
        assertEquals("Subject \"dogs\" requires plural verb\nCheck agreement.", grammar.message)
        assertEquals(42L, grammar.paragraphId)
        assertEquals(4, grammar.utf16Start)
        assertEquals(8, grammar.utf16End)
        assertEquals(listOf("run", "walk"), grammar.suggestions)

        val compliance = parsed.complianceIssue
        assertNotNull(compliance)
        assertEquals("SEC-10", compliance!!.ruleId)
        assertEquals("Clarity & Tone", compliance.ruleTitle)
        assertEquals("Section 2.1", compliance.sourceRef)
        assertEquals(listOf("sent"), compliance.suggestions)

        assertEquals("quick", parsed.synonymWord)
        assertEquals(listOf("fast", "swift", "rapid"), parsed.synonyms)
        assertTrue(parsed.inTable)
        assertTrue(parsed.hasSelection)
        assertFalse(parsed.hasDrawing)
        assertTrue(parsed.hasHyperlink)
        assertEquals(7L, parsed.hyperlinkId)
        assertTrue(parsed.canUndo)
        assertFalse(parsed.canRedo)
        assertTrue(parsed.canAddComment)
        assertEquals(99L, parsed.activeRevisionGroupId)
        assertTrue(parsed.canAcceptChange)
        assertTrue(parsed.canRejectChange)
        assertEquals(15L, parsed.activeCommentId)
        assertTrue(parsed.activeCommentIsCurrentUser)
        assertTrue(parsed.canEditComment)
        assertTrue(parsed.canRemoveComment)

        val minimalJson = """
            {
              "spellingWord": null,
              "suggestions": [],
              "grammarIssue": null,
              "complianceIssue": null,
              "synonymWord": null,
              "synonyms": [],
              "inTable": false,
              "hasSelection": false,
              "hasDrawing": false,
              "hasHyperlink": false,
              "canUndo": false,
              "canRedo": false,
              "canAddComment": false,
              "canAcceptChange": false,
              "canRejectChange": false,
              "canEditComment": false,
              "canRemoveComment": false
            }
        """.trimIndent()
        val minimal = ContextMenuSnapshotParser.parse(minimalJson)
        assertNull(minimal.spellingWord)
        assertNull(minimal.grammarIssue)
        assertNull(minimal.complianceIssue)
        assertFalse(minimal.canUndo)

        assertNull(ContextMenuSnapshotParser.parseOrNull(""))
        assertNull(ContextMenuSnapshotParser.parseOrNull("{invalid json"))
    }
}
