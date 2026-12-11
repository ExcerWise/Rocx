package dev.rocx.input

import android.content.Context
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputMethodManager
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidSelectionState
import kotlin.math.max
import kotlin.math.min

/**
 * Callback interface notifying the host view and Compose state when IME or key edits occur.
 */
interface DocumentInputListener {
    /**
     * Called after an input operation completes or batch edit finishes.
     *
     * @param state Latest caret, selection, and composing span snapshot.
     * @param contentMutated True when document text or formatting changed and tiles must refresh.
     */
    fun onDocumentInputUpdated(state: AndroidSelectionState, contentMutated: Boolean)
}

/**
 * Pure Kotlin UTF-16 range, surrogate-pair, and Hangul-safe IME math helpers.
 */
object ImeRangeMath {
    /**
     * Orders and clamps `[start, end)` to `[0, maxLength]`.
     */
    fun clampRange(start: Int, end: Int, maxLength: Int): IntRange {
        val safeMax = maxLength.coerceAtLeast(0)
        val lo = min(start, end).coerceIn(0, safeMax)
        val hi = max(start, end).coerceIn(lo, safeMax)
        return lo until hi
    }

    /**
     * Ensures [offset] does not split a UTF-16 surrogate pair in [text].
     * When [offset] lands between a high surrogate and low surrogate, snaps backward by default
     * or forward when [expandRight] is true.
     */
    fun snapToSurrogateBoundary(
        text: CharSequence,
        offset: Int,
        expandRight: Boolean = false,
    ): Int {
        val len = text.length
        val clamped = offset.coerceIn(0, len)
        if (clamped > 0 &&
            clamped < len &&
            Character.isHighSurrogate(text[clamped - 1]) &&
            Character.isLowSurrogate(text[clamped])
        ) {
            return if (expandRight) clamped + 1 else clamped - 1
        }
        return clamped
    }

    /**
     * Clamps `[start, end)` to [text] bounds while snapping both endpoints off split surrogates.
     */
    fun clampSafeSelection(text: CharSequence, start: Int, end: Int): Pair<Int, Int> {
        val len = text.length
        val rawLo = min(start, end).coerceIn(0, len)
        val rawHi = max(start, end).coerceIn(rawLo, len)
        val lo = snapToSurrogateBoundary(text, rawLo, expandRight = false)
        val hi = snapToSurrogateBoundary(text, rawHi, expandRight = true).coerceAtLeast(lo)
        return lo to hi
    }

    /**
     * Resolves the UTF-16 target range `[start, end)` for a composing or commit replacement.
     * Prefers an active composing span when present; otherwise uses the active selection range.
     */
    fun resolveReplacementRange(
        selectionStart: Int,
        selectionEnd: Int,
        composingStart: Int?,
        composingEnd: Int?,
        paragraphLength: Int,
    ): Pair<Int, Int> {
        val safeMax = paragraphLength.coerceAtLeast(0)
        val rawStart = composingStart ?: selectionStart
        val rawEnd = composingEnd ?: selectionEnd
        val lo = min(rawStart, rawEnd).coerceIn(0, safeMax)
        val hi = max(rawStart, rawEnd).coerceIn(lo, safeMax)
        return lo to hi
    }

    /**
     * Computes the desired caret UTF-16 offset after replacing `[replaceStart, ...)` with
     * [insertedLength] UTF-16 code units following Android's `InputConnection` `newCursorPosition`
     * contract:
     * - `newCursorPosition > 0`: relative to end of inserted text (`replaceStart + insertedLength + newCursorPosition - 1`)
     * - `newCursorPosition <= 0`: relative to start of inserted text (`replaceStart + newCursorPosition`)
     */
    fun computeCursorAfterEdit(
        replaceStart: Int,
        insertedLength: Int,
        newCursorPosition: Int,
        totalLengthAfterEdit: Int,
    ): Int {
        val safeTotal = totalLengthAfterEdit.coerceAtLeast(0)
        val raw = if (newCursorPosition > 0) {
            replaceStart + insertedLength + (newCursorPosition - 1)
        } else {
            replaceStart + newCursorPosition
        }
        return raw.coerceIn(0, safeTotal)
    }

    /**
     * Extracts up to [maxChars] UTF-16 code units before [selectionStart] without splitting
     * leading surrogate pairs.
     */
    fun sliceBeforeCursor(text: CharSequence, selectionStart: Int, maxChars: Int): String {
        if (maxChars <= 0 || text.isEmpty()) return ""
        val end = snapToSurrogateBoundary(text, selectionStart, expandRight = false)
        if (end <= 0) return ""
        val rawStart = (end - maxChars).coerceAtLeast(0)
        val start = snapToSurrogateBoundary(text, rawStart, expandRight = false).coerceAtMost(end)
        return text.subSequence(start, end).toString()
    }

    /**
     * Extracts up to [maxChars] UTF-16 code units after [selectionEnd] without splitting
     * trailing surrogate pairs.
     */
    fun sliceAfterCursor(text: CharSequence, selectionEnd: Int, maxChars: Int): String {
        if (maxChars <= 0 || text.isEmpty()) return ""
        val start = snapToSurrogateBoundary(text, selectionEnd, expandRight = true)
        if (start >= text.length) return ""
        val rawEnd = (start + maxChars).coerceAtMost(text.length)
        val end = snapToSurrogateBoundary(text, rawEnd, expandRight = false).coerceAtLeast(start)
        return text.subSequence(start, end).toString()
    }

    /**
     * Converts a count of Unicode code points before [cursorUtf16] into UTF-16 code units.
     */
    fun codePointsToUtf16Before(text: CharSequence, cursorUtf16: Int, codePoints: Int): Int {
        if (codePoints <= 0 || text.isEmpty()) return 0
        val end = snapToSurrogateBoundary(text, cursorUtf16, expandRight = false)
        var pos = end
        var remaining = codePoints
        while (pos > 0 && remaining > 0) {
            val ch = text[pos - 1]
            pos = if (Character.isLowSurrogate(ch) && pos >= 2 && Character.isHighSurrogate(text[pos - 2])) {
                pos - 2
            } else {
                pos - 1
            }
            remaining--
        }
        return (end - pos).coerceAtLeast(0)
    }

    /**
     * Converts a count of Unicode code points after [cursorUtf16] into UTF-16 code units.
     */
    fun codePointsToUtf16After(text: CharSequence, cursorUtf16: Int, codePoints: Int): Int {
        if (codePoints <= 0 || text.isEmpty()) return 0
        val start = snapToSurrogateBoundary(text, cursorUtf16, expandRight = true)
        var pos = start
        var remaining = codePoints
        while (pos < text.length && remaining > 0) {
            val ch = text[pos]
            pos = if (Character.isHighSurrogate(ch) && pos + 1 < text.length && Character.isLowSurrogate(text[pos + 1])) {
                pos + 2
            } else {
                pos + 1
            }
            remaining--
        }
        return (pos - start).coerceAtLeast(0)
    }

    /**
     * Returns true when [ch] is a Hangul Jamo, Compatibility Jamo, or Precomposed Syllable.
     */
    fun isHangulChar(ch: Char): Boolean {
        val code = ch.code
        return code in 0x1100..0x11FF || // Hangul Jamo
            code in 0x3130..0x318F || // Hangul Compatibility Jamo
            code in 0xA960..0xA97F || // Hangul Jamo Extended-A
            code in 0xAC00..0xD7AF || // Hangul Syllables
            code in 0xD7B0..0xD7FF // Hangul Jamo Extended-B
    }
}

/**
 * Android `InputConnection` implementation bridging soft keyboards (Gboard, SwiftKey, Samsung,
 * CJK/Hangul IMEs) and stylus handwriting directly to [AndroidDocumentHandle].
 */
class RocxInputConnection(
    private val targetView: View,
    private val doc: AndroidDocumentHandle,
    private val hardwareKeyDispatcher: HardwareKeyDispatcher? = null,
    private val inputListener: DocumentInputListener? = null,
) : BaseInputConnection(targetView, true) {
    private var batchDepth: Int = 0
    private var pendingMutationNotify: Boolean = false
    private var pendingSelectionNotify: Boolean = false
    private var extractedTextToken: Int = 0
    private var monitorExtractedText: Boolean = false

    override fun beginBatchEdit(): Boolean {
        batchDepth++
        return true
    }

    override fun endBatchEdit(): Boolean {
        if (batchDepth > 0) {
            batchDepth--
        }
        if (batchDepth == 0 && (pendingMutationNotify || pendingSelectionNotify)) {
            val mutated = pendingMutationNotify
            pendingMutationNotify = false
            pendingSelectionNotify = false
            dispatchStateSync(contentMutated = mutated)
        }
        return batchDepth > 0
    }

    override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
        val composing = text?.toString().orEmpty()
        return runCatching {
            val state = doc.selectionState()
            val paraLen = doc.activeParagraphText()?.length ?: max(
                state.utf16End.toInt(),
                state.composingEnd?.toInt() ?: 0,
            )
            val (start, end) = ImeRangeMath.resolveReplacementRange(
                selectionStart = state.utf16Start.toInt(),
                selectionEnd = state.utf16End.toInt(),
                composingStart = state.composingStart?.toInt(),
                composingEnd = state.composingEnd?.toInt(),
                paragraphLength = paraLen,
            )
            doc.imeSetComposingInRange(start.toUInt(), end.toUInt(), composing)

            if (newCursorPosition != 1) {
                val updatedLen = doc.activeParagraphText()?.length ?: (start + composing.length)
                val targetCursor = ImeRangeMath.computeCursorAfterEdit(
                    replaceStart = start,
                    insertedLength = composing.length,
                    newCursorPosition = newCursorPosition,
                    totalLengthAfterEdit = updatedLen,
                )
                doc.imeSetSelection(targetCursor.toUInt(), targetCursor.toUInt())
            }
            notifyOrDefer(contentMutated = true)
            true
        }.getOrDefault(false)
    }

    override fun setComposingRegion(start: Int, end: Int): Boolean {
        return runCatching {
            val paraText = doc.activeParagraphText().orEmpty()
            val (lo, hi) = ImeRangeMath.clampSafeSelection(paraText, start, end)
            val slice = if (lo < hi) paraText.substring(lo, hi) else ""
            doc.imeSetComposingInRange(lo.toUInt(), hi.toUInt(), slice)
            notifyOrDefer(contentMutated = false)
            true
        }.getOrDefault(false)
    }

    override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
        val committed = text?.toString().orEmpty()
        return runCatching {
            val state = doc.selectionState()
            val paraLen = doc.activeParagraphText()?.length ?: max(
                state.utf16End.toInt(),
                state.composingEnd?.toInt() ?: 0,
            )
            val (start, end) = ImeRangeMath.resolveReplacementRange(
                selectionStart = state.utf16Start.toInt(),
                selectionEnd = state.utf16End.toInt(),
                composingStart = state.composingStart?.toInt(),
                composingEnd = state.composingEnd?.toInt(),
                paragraphLength = paraLen,
            )
            doc.imeReplaceRange(start.toUInt(), end.toUInt(), committed)

            if (newCursorPosition != 1) {
                val updatedLen = doc.activeParagraphText()?.length ?: (start + committed.length)
                val targetCursor = ImeRangeMath.computeCursorAfterEdit(
                    replaceStart = start,
                    insertedLength = committed.length,
                    newCursorPosition = newCursorPosition,
                    totalLengthAfterEdit = updatedLen,
                )
                doc.imeSetSelection(targetCursor.toUInt(), targetCursor.toUInt())
            }
            notifyOrDefer(contentMutated = true)
            true
        }.getOrDefault(false)
    }

    override fun finishComposingText(): Boolean {
        return runCatching {
            doc.imeFinishComposing()
            notifyOrDefer(contentMutated = false)
            true
        }.getOrDefault(false)
    }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
        val before = beforeLength.coerceAtLeast(0)
        val after = afterLength.coerceAtLeast(0)
        if (before == 0 && after == 0) {
            return true
        }
        return runCatching {
            doc.imeDeleteSurrounding(before.toUInt(), after.toUInt())
            notifyOrDefer(contentMutated = true)
            true
        }.getOrDefault(false)
    }

    override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean {
        val beforeCp = beforeLength.coerceAtLeast(0)
        val afterCp = afterLength.coerceAtLeast(0)
        if (beforeCp == 0 && afterCp == 0) {
            return true
        }
        return runCatching {
            val state = doc.selectionState()
            val paraText = doc.activeParagraphText().orEmpty()
            val selLo = min(state.utf16Start.toInt(), state.utf16End.toInt())
            val selHi = max(state.utf16Start.toInt(), state.utf16End.toInt())
            val beforeU16 = ImeRangeMath.codePointsToUtf16Before(paraText, selLo, beforeCp)
            val afterU16 = ImeRangeMath.codePointsToUtf16After(paraText, selHi, afterCp)
            if (beforeU16 > 0 || afterU16 > 0) {
                doc.imeDeleteSurrounding(beforeU16.toUInt(), afterU16.toUInt())
                notifyOrDefer(contentMutated = true)
            }
            true
        }.getOrDefault(false)
    }

    override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence? {
        if (n <= 0) return ""
        return runCatching {
            val state = doc.selectionState()
            val selStart = min(state.utf16Start.toInt(), state.utf16End.toInt())
            if (selStart <= 0) return ""
            val sliceStart = max(0L, selStart.toLong() - n.toLong() - 1L).toInt()
            val window = doc.imeTextForRange(sliceStart.toUInt(), selStart.toUInt())
            ImeRangeMath.sliceBeforeCursor(window, window.length, n)
        }.getOrDefault("")
    }

    override fun getTextAfterCursor(n: Int, flags: Int): CharSequence? {
        if (n <= 0) return ""
        return runCatching {
            val state = doc.selectionState()
            val selEnd = max(state.utf16Start.toInt(), state.utf16End.toInt())
            val paraText = doc.activeParagraphText()
            if (paraText != null) {
                ImeRangeMath.sliceAfterCursor(paraText, selEnd, n)
            } else {
                val sliceEnd = min(Int.MAX_VALUE.toLong(), selEnd.toLong() + n.toLong() + 1L).toInt()
                val window = doc.imeTextForRange(selEnd.toUInt(), sliceEnd.toUInt())
                ImeRangeMath.sliceAfterCursor(window, 0, n)
            }
        }.getOrDefault("")
    }

    override fun getSelectedText(flags: Int): CharSequence? {
        return runCatching {
            val state = doc.selectionState()
            if (!state.hasSelection) {
                return null
            }
            if (state.selectedText.isNotEmpty()) {
                return state.selectedText
            }
            val lo = min(state.utf16Start.toInt(), state.utf16End.toInt())
            val hi = max(state.utf16Start.toInt(), state.utf16End.toInt())
            if (hi > lo) {
                doc.imeTextForRange(lo.toUInt(), hi.toUInt())
            } else {
                null
            }
        }.getOrNull()
    }

    override fun setSelection(start: Int, end: Int): Boolean {
        return runCatching {
            val paraText = doc.activeParagraphText().orEmpty()
            val (lo, hi) = ImeRangeMath.clampSafeSelection(paraText, start, end)
            doc.imeSetSelection(lo.toUInt(), hi.toUInt())
            notifyOrDefer(contentMutated = false)
            true
        }.getOrDefault(false)
    }

    override fun getExtractedText(request: ExtractedTextRequest?, flags: Int): ExtractedText? {
        val state = runCatching { doc.selectionState() }.getOrNull() ?: return null
        val paraText = runCatching { doc.activeParagraphText() }.getOrNull().orEmpty()
        if (request != null && (flags and GET_EXTRACTED_TEXT_MONITOR) != 0) {
            extractedTextToken = request.token
            monitorExtractedText = true
        }
        return buildExtractedText(paraText, state)
    }

    override fun sendKeyEvent(event: KeyEvent?): Boolean {
        if (event == null) return false
        if (hardwareKeyDispatcher != null && hardwareKeyDispatcher.dispatchKeyEvent(event)) {
            return true
        }
        return false
    }

    override fun closeConnection() {
        runCatching { doc.imeFinishComposing() }
        monitorExtractedText = false
        super.closeConnection()
    }

    /**
     * Pushes the latest selection/composing/extracted state to Android's [InputMethodManager]
     * without requiring a keystroke round-trip (for example after tap or handle drag).
     */
    fun syncFromDocument(state: AndroidSelectionState) {
        updateImmState(state)
    }

    private fun notifyOrDefer(contentMutated: Boolean) {
        if (batchDepth > 0) {
            pendingSelectionNotify = true
            if (contentMutated) {
                pendingMutationNotify = true
            }
            return
        }
        dispatchStateSync(contentMutated = contentMutated)
    }

    private fun dispatchStateSync(contentMutated: Boolean) {
        val state = runCatching { doc.selectionState() }.getOrNull() ?: return
        updateImmState(state)
        inputListener?.onDocumentInputUpdated(state = state, contentMutated = contentMutated)
    }

    private fun updateImmState(state: AndroidSelectionState) {
        val imm = targetView.context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
            ?: return
        val compStart = state.composingStart?.toInt() ?: -1
        val compEnd = state.composingEnd?.toInt() ?: -1
        imm.updateSelection(
            targetView,
            state.utf16Start.toInt(),
            state.utf16End.toInt(),
            compStart,
            compEnd,
        )
        if (monitorExtractedText && extractedTextToken != 0) {
            val paraText = runCatching { doc.activeParagraphText() }.getOrNull().orEmpty()
            imm.updateExtractedText(targetView, extractedTextToken, buildExtractedText(paraText, state))
        }
    }

    private fun buildExtractedText(
        paragraphText: String,
        state: AndroidSelectionState,
    ): ExtractedText {
        val len = paragraphText.length
        return ExtractedText().apply {
            text = paragraphText
            startOffset = 0
            partialStartOffset = -1
            partialEndOffset = -1
            selectionStart = state.utf16Start.toInt().coerceIn(0, len)
            selectionEnd = state.utf16End.toInt().coerceIn(0, len)
            flags = if (state.hasSelection) ExtractedText.FLAG_SELECTING else 0
        }
    }
}
