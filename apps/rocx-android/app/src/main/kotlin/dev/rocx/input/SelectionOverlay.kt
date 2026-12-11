package dev.rocx.input

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Redo
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.outlined.AddComment
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.ContentCut
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.FormatBold
import androidx.compose.material.icons.outlined.FormatItalic
import androidx.compose.material.icons.outlined.FormatUnderlined
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import uniffi.rocx_android.AndroidSelectionState
import kotlin.math.roundToInt

/**
 * Grammar diagnostic snapshot embedded inside `contextMenuJson`.
 */
data class GrammarIssueSnapshot(
    val category: String,
    val ruleCode: String,
    val message: String,
    val paragraphId: Long?,
    val utf16Start: Int,
    val utf16End: Int,
    val suggestions: List<String>,
)

/**
 * Compliance diagnostic snapshot embedded inside `contextMenuJson`.
 */
data class ComplianceIssueSnapshot(
    val ruleId: String,
    val ruleTitle: String,
    val language: String,
    val message: String,
    val sourceRef: String?,
    val currentText: String?,
    val suggestions: List<String>,
)

/**
 * Parsed context-menu state produced by `AndroidDocumentHandle.contextMenuJson`.
 */
data class ContextMenuSnapshot(
    val spellingWord: String? = null,
    val suggestions: List<String> = emptyList(),
    val grammarIssue: GrammarIssueSnapshot? = null,
    val complianceIssue: ComplianceIssueSnapshot? = null,
    val synonymWord: String? = null,
    val synonyms: List<String> = emptyList(),
    val inTable: Boolean = false,
    val hasSelection: Boolean = false,
    val hasDrawing: Boolean = false,
    val hasHyperlink: Boolean = false,
    val hyperlinkId: Long? = null,
    val canUndo: Boolean = false,
    val canRedo: Boolean = false,
    val canAddComment: Boolean = false,
    val activeRevisionGroupId: Long? = null,
    val canAcceptChange: Boolean = false,
    val canRejectChange: Boolean = false,
    val activeCommentId: Long? = null,
    val activeCommentIsCurrentUser: Boolean = false,
    val canEditComment: Boolean = false,
    val canRemoveComment: Boolean = false,
)

/**
 * Pure Kotlin JSON parser for `AndroidDocumentHandle.contextMenuJson` payloads so JVM unit tests
 * run without Android `org.json` runtime stubs.
 */
object ContextMenuSnapshotParser {
    /**
     * Parses [json] into a [ContextMenuSnapshot], throwing [IllegalArgumentException] if the root
     * value is malformed or not a JSON object.
     */
    fun parse(json: String): ContextMenuSnapshot {
        val root = MiniJsonReader(json).parseRootObject()
        val grammarMap = root.optObject("grammarIssue")
        val complianceMap = root.optObject("complianceIssue")
        return ContextMenuSnapshot(
            spellingWord = root.optString("spellingWord"),
            suggestions = root.optStringList("suggestions"),
            grammarIssue = grammarMap?.let { g ->
                GrammarIssueSnapshot(
                    category = g.optString("category").orEmpty(),
                    ruleCode = g.optString("ruleCode").orEmpty(),
                    message = g.optString("message").orEmpty(),
                    paragraphId = g.optLong("paragraphId"),
                    utf16Start = g.optLong("utf16Start")?.toInt() ?: 0,
                    utf16End = g.optLong("utf16End")?.toInt() ?: 0,
                    suggestions = g.optStringList("suggestions"),
                )
            },
            complianceIssue = complianceMap?.let { c ->
                ComplianceIssueSnapshot(
                    ruleId = c.optString("ruleId").orEmpty(),
                    ruleTitle = c.optString("ruleTitle").orEmpty(),
                    language = c.optString("language").orEmpty(),
                    message = c.optString("message").orEmpty(),
                    sourceRef = c.optString("sourceRef"),
                    currentText = c.optString("currentText"),
                    suggestions = c.optStringList("suggestions"),
                )
            },
            synonymWord = root.optString("synonymWord"),
            synonyms = root.optStringList("synonyms"),
            inTable = root.optBoolean("inTable"),
            hasSelection = root.optBoolean("hasSelection"),
            hasDrawing = root.optBoolean("hasDrawing"),
            hasHyperlink = root.optBoolean("hasHyperlink"),
            hyperlinkId = root.optLong("hyperlinkId"),
            canUndo = root.optBoolean("canUndo"),
            canRedo = root.optBoolean("canRedo"),
            canAddComment = root.optBoolean("canAddComment"),
            activeRevisionGroupId = root.optLong("activeRevisionGroupId"),
            canAcceptChange = root.optBoolean("canAcceptChange"),
            canRejectChange = root.optBoolean("canRejectChange"),
            activeCommentId = root.optLong("activeCommentId"),
            activeCommentIsCurrentUser = root.optBoolean("activeCommentIsCurrentUser"),
            canEditComment = root.optBoolean("canEditComment"),
            canRemoveComment = root.optBoolean("canRemoveComment"),
        )
    }

    /**
     * Parses [json] into a [ContextMenuSnapshot], returning `null` if parsing fails.
     */
    fun parseOrNull(json: String?): ContextMenuSnapshot? {
        if (json.isNullOrBlank()) return null
        return runCatching { parse(json) }.getOrNull()
    }

    private fun Map<String, Any?>.optString(key: String): String? =
        this[key] as? String

    private fun Map<String, Any?>.optBoolean(key: String): Boolean =
        this[key] as? Boolean ?: false

    private fun Map<String, Any?>.optLong(key: String): Long? =
        when (val v = this[key]) {
            is Long -> v
            is Double -> v.toLong()
            else -> null
        }

    private fun Map<String, Any?>.optStringList(key: String): List<String> {
        val raw = this[key] as? List<*> ?: return emptyList()
        return raw.mapNotNull { it as? String }
    }

    @Suppress("UNCHECKED_CAST")
    private fun Map<String, Any?>.optObject(key: String): Map<String, Any?>? =
        this[key] as? Map<String, Any?>

    private class MiniJsonReader(private val input: String) {
        private var pos: Int = 0

        fun parseRootObject(): Map<String, Any?> {
            skipWhitespace()
            val value = readObject()
            skipWhitespace()
            if (pos != input.length) {
                throw IllegalArgumentException("Unexpected trailing JSON content at index $pos")
            }
            return value
        }

        private fun readValue(): Any? {
            skipWhitespace()
            if (pos >= input.length) {
                throw IllegalArgumentException("Unexpected end of JSON input")
            }
            return when (val ch = input[pos]) {
                '{' -> readObject()
                '[' -> readArray()
                '"' -> readString()
                't' -> readLiteral("true", true)
                'f' -> readLiteral("false", false)
                'n' -> readLiteral("null", null)
                '-', in '0'..'9' -> readNumber()
                else -> throw IllegalArgumentException("Unexpected JSON token '$ch' at index $pos")
            }
        }

        private fun readObject(): Map<String, Any?> {
            expect('{')
            val map = LinkedHashMap<String, Any?>()
            skipWhitespace()
            if (peek('}')) {
                pos++
                return map
            }
            while (true) {
                skipWhitespace()
                val key = readString()
                skipWhitespace()
                expect(':')
                val value = readValue()
                map[key] = value
                skipWhitespace()
                if (peek('}')) {
                    pos++
                    return map
                }
                expect(',')
            }
        }

        private fun readArray(): List<Any?> {
            expect('[')
            val list = ArrayList<Any?>()
            skipWhitespace()
            if (peek(']')) {
                pos++
                return list
            }
            while (true) {
                list += readValue()
                skipWhitespace()
                if (peek(']')) {
                    pos++
                    return list
                }
                expect(',')
            }
        }

        private fun readString(): String {
            expect('"')
            val sb = StringBuilder()
            while (pos < input.length) {
                val ch = input[pos++]
                when (ch) {
                    '"' -> return sb.toString()
                    '\\' -> {
                        if (pos >= input.length) {
                            throw IllegalArgumentException("Unterminated JSON escape sequence")
                        }
                        when (val esc = input[pos++]) {
                            '"', '\\', '/' -> sb.append(esc)
                            'b' -> sb.append('\b')
                            'f' -> sb.append('\u000C')
                            'n' -> sb.append('\n')
                            'r' -> sb.append('\r')
                            't' -> sb.append('\t')
                            'u' -> {
                                if (pos + 4 > input.length) {
                                    throw IllegalArgumentException("Incomplete unicode escape at index $pos")
                                }
                                val hex = input.substring(pos, pos + 4)
                                val code = hex.toIntOrNull(16)
                                    ?: throw IllegalArgumentException("Invalid unicode escape '\\u$hex'")
                                sb.append(code.toChar())
                                pos += 4
                            }
                            else -> throw IllegalArgumentException("Invalid JSON escape '\\$esc'")
                        }
                    }
                    else -> sb.append(ch)
                }
            }
            throw IllegalArgumentException("Unterminated JSON string")
        }

        private fun readNumber(): Number {
            val start = pos
            if (peek('-')) pos++
            while (pos < input.length && input[pos] in '0'..'9') pos++
            var isFloat = false
            if (pos < input.length && input[pos] == '.') {
                isFloat = true
                pos++
                while (pos < input.length && input[pos] in '0'..'9') pos++
            }
            if (pos < input.length && (input[pos] == 'e' || input[pos] == 'E')) {
                isFloat = true
                pos++
                if (pos < input.length && (input[pos] == '+' || input[pos] == '-')) pos++
                while (pos < input.length && input[pos] in '0'..'9') pos++
            }
            val token = input.substring(start, pos)
            return if (isFloat) {
                token.toDoubleOrNull()
                    ?: throw IllegalArgumentException("Invalid JSON float '$token'")
            } else {
                token.toLongOrNull()
                    ?: token.toDoubleOrNull()
                    ?: throw IllegalArgumentException("Invalid JSON integer '$token'")
            }
        }

        private fun <T> readLiteral(expected: String, result: T): T {
            if (!input.startsWith(expected, startIndex = pos)) {
                throw IllegalArgumentException("Expected '$expected' at index $pos")
            }
            pos += expected.length
            return result
        }

        private fun skipWhitespace() {
            while (pos < input.length && input[pos].isWhitespace()) {
                pos++
            }
        }

        private fun peek(expected: Char): Boolean = pos < input.length && input[pos] == expected

        private fun expect(expected: Char) {
            if (pos >= input.length || input[pos] != expected) {
                throw IllegalArgumentException("Expected '$expected' at index $pos")
            }
            pos++
        }
    }
}

/**
 * Overlay rendering the blinking text caret, translucent selection highlights, draggable
 * start/end teardrop selection handles, floating contextual formatting/clipboard pill, and
 * right-click / long-press proofing/review `DropdownMenu`.
 */
@Composable
fun SelectionOverlay(
    selectionState: AndroidSelectionState?,
    pageToScreenOffset: (pageIndex: Int, xPt: Double, yPt: Double) -> Offset?,
    pxPerPt: Float,
    isFocused: Boolean,
    contextMenuSnapshot: ContextMenuSnapshot?,
    contextMenuAnchorPx: Offset?,
    onDismissContextMenu: () -> Unit,
    onDragHandle: (isStartHandle: Boolean, screenX: Float, screenY: Float) -> Unit,
    onDragHandleFinished: () -> Unit = {},
    onCut: () -> Unit,
    onCopy: () -> Unit,
    onPaste: (pasteMode: String) -> Unit,
    onToggleBold: () -> Unit,
    onToggleItalic: () -> Unit,
    onToggleUnderline: () -> Unit,
    onAddComment: () -> Unit,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onApplySpellingSuggestion: (replacement: String) -> Unit,
    onIgnoreSpellingWord: (word: String) -> Unit = {},
    onAddSpellingWordToDictionary: (word: String) -> Unit = {},
    onApplyGrammarSuggestion: (issue: GrammarIssueSnapshot, replacement: String) -> Unit,
    onApplySynonym: (synonym: String) -> Unit = {},
    onAcceptChange: () -> Unit,
    onRejectChange: () -> Unit,
    onEditComment: () -> Unit = {},
    onRemoveComment: () -> Unit = {},
    activeFloatingFormats: Set<String> = emptySet(),
    modifier: Modifier = Modifier,
) {
    val density = LocalDensity.current
    var overlayWidthPx by remember { mutableIntStateOf(0) }
    var overlayHeightPx by remember { mutableIntStateOf(0) }
    var isDraggingHandle by remember { mutableStateOf(false) }

    var caretVisible by remember { mutableStateOf(true) }
    LaunchedEffect(
        isFocused,
        selectionState?.caretPageIndex,
        selectionState?.caretXPt,
        selectionState?.caretTopPt,
        selectionState?.hasSelection,
    ) {
        if (!isFocused || selectionState == null || selectionState.hasSelection) {
            caretVisible = false
            return@LaunchedEffect
        }
        caretVisible = true
        while (true) {
            delay(530L)
            caretVisible = !caretVisible
        }
    }

    val primaryColor = MaterialTheme.colorScheme.primary
    val highlightColor = primaryColor.copy(alpha = 0.28f)
    val caretWidthPx = with(density) { 2.dp.toPx() }

    val screenRects = remember(selectionState, pageToScreenOffset, pxPerPt, overlayWidthPx, overlayHeightPx) {
        selectionState?.selectionRects?.mapNotNull { rect ->
            val topLeft = pageToScreenOffset(rect.pageIndex.toInt(), rect.leftPt, rect.topPt)
                ?: return@mapNotNull null
            val w = (rect.widthPt.toFloat() * pxPerPt).coerceAtLeast(1f)
            val h = (rect.heightPt.toFloat() * pxPerPt).coerceAtLeast(1f)
            topLeft to Size(w, h)
        }.orEmpty()
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .onSizeChanged { size ->
                overlayWidthPx = size.width
                overlayHeightPx = size.height
            },
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            if (selectionState == null) return@Canvas

            screenRects.forEach { (topLeft, size) ->
                drawRect(
                    color = highlightColor,
                    topLeft = topLeft,
                    size = size,
                )
            }

            if (!selectionState.hasSelection && caretVisible) {
                val caretOrigin = pageToScreenOffset(
                    selectionState.caretPageIndex.toInt(),
                    selectionState.caretXPt,
                    selectionState.caretTopPt,
                )
                if (caretOrigin != null) {
                    val caretH = (selectionState.caretHeightPt.toFloat() * pxPerPt).coerceAtLeast(8f)
                    drawRect(
                        color = primaryColor,
                        topLeft = Offset(caretOrigin.x - caretWidthPx / 2f, caretOrigin.y),
                        size = Size(caretWidthPx, caretH),
                    )
                }
            }
        }

        if (selectionState != null && selectionState.hasSelection && selectionState.selectionRects.isNotEmpty()) {
            val firstRaw = selectionState.selectionRects.first()
            val lastRaw = selectionState.selectionRects.last()
            val startTopLeft = pageToScreenOffset(firstRaw.pageIndex.toInt(), firstRaw.leftPt, firstRaw.topPt)
            val endTopLeft = pageToScreenOffset(lastRaw.pageIndex.toInt(), lastRaw.leftPt, lastRaw.topPt)

            if (startTopLeft != null) {
                val startH = (firstRaw.heightPt.toFloat() * pxPerPt).coerceAtLeast(1f)
                SelectionTeardropHandle(
                    isStartHandle = true,
                    anchorPx = Offset(startTopLeft.x, startTopLeft.y + startH),
                    color = primaryColor,
                    onDragStart = { isDraggingHandle = true },
                    onDrag = { x, y -> onDragHandle(true, x, y) },
                    onDragEnd = {
                        isDraggingHandle = false
                        onDragHandleFinished()
                    },
                )
            }

            if (endTopLeft != null) {
                val endW = (lastRaw.widthPt.toFloat() * pxPerPt).coerceAtLeast(1f)
                val endH = (lastRaw.heightPt.toFloat() * pxPerPt).coerceAtLeast(1f)
                SelectionTeardropHandle(
                    isStartHandle = false,
                    anchorPx = Offset(endTopLeft.x + endW, endTopLeft.y + endH),
                    color = primaryColor,
                    onDragStart = { isDraggingHandle = true },
                    onDrag = { x, y -> onDragHandle(false, x, y) },
                    onDragEnd = {
                        isDraggingHandle = false
                        onDragHandleFinished()
                    },
                )
            }

            if (!isDraggingHandle && contextMenuAnchorPx == null && screenRects.isNotEmpty()) {
                FloatingSelectionPill(
                    selectionBounds = screenRects,
                    overlayWidthPx = overlayWidthPx,
                    overlayHeightPx = overlayHeightPx,
                    activeFormats = activeFloatingFormats,
                    onCut = onCut,
                    onCopy = onCopy,
                    onPaste = { onPaste(ClipboardModeHelper.DEFAULT) },
                    onToggleBold = onToggleBold,
                    onToggleItalic = onToggleItalic,
                    onToggleUnderline = onToggleUnderline,
                    onAddComment = onAddComment,
                )
            }
        }

        if (contextMenuSnapshot != null && contextMenuAnchorPx != null) {
            Box(
                modifier = Modifier
                    .offset {
                        IntOffset(
                            contextMenuAnchorPx.x.roundToInt().coerceIn(0, overlayWidthPx.coerceAtLeast(0)),
                            contextMenuAnchorPx.y.roundToInt().coerceIn(0, overlayHeightPx.coerceAtLeast(0)),
                        )
                    }
                    .size(1.dp),
            ) {
                DocumentContextMenu(
                    expanded = true,
                    snapshot = contextMenuSnapshot,
                    onDismiss = onDismissContextMenu,
                    onCut = onCut,
                    onCopy = onCopy,
                    onPaste = onPaste,
                    onUndo = onUndo,
                    onRedo = onRedo,
                    onAddComment = onAddComment,
                    onEditComment = onEditComment,
                    onRemoveComment = onRemoveComment,
                    onApplySpellingSuggestion = onApplySpellingSuggestion,
                    onIgnoreSpellingWord = onIgnoreSpellingWord,
                    onAddSpellingWordToDictionary = onAddSpellingWordToDictionary,
                    onApplyGrammarSuggestion = onApplyGrammarSuggestion,
                    onApplySynonym = onApplySynonym,
                    onAcceptChange = onAcceptChange,
                    onRejectChange = onRejectChange,
                )
            }
        }
    }
}

@Composable
private fun SelectionTeardropHandle(
    isStartHandle: Boolean,
    anchorPx: Offset,
    color: Color,
    onDragStart: () -> Unit,
    onDrag: (screenX: Float, screenY: Float) -> Unit,
    onDragEnd: () -> Unit,
) {
    val density = LocalDensity.current
    val touchSizeDp = 36.dp
    val touchSizePx = with(density) { touchSizeDp.toPx() }
    val currentAnchor by rememberUpdatedState(anchorPx)
    val currentOnDragStart by rememberUpdatedState(onDragStart)
    val currentOnDrag by rememberUpdatedState(onDrag)
    val currentOnDragEnd by rememberUpdatedState(onDragEnd)

    val offsetX = if (isStartHandle) {
        (anchorPx.x - touchSizePx * 0.75f).roundToInt()
    } else {
        (anchorPx.x - touchSizePx * 0.25f).roundToInt()
    }
    val offsetY = anchorPx.y.roundToInt()

    Box(
        modifier = Modifier
            .offset { IntOffset(offsetX, offsetY) }
            .size(touchSizeDp)
            .pointerInput(isStartHandle) {
                var activeDragX = 0f
                var activeDragY = 0f
                detectDragGestures(
                    onDragStart = {
                        activeDragX = currentAnchor.x
                        activeDragY = currentAnchor.y
                        currentOnDragStart()
                    },
                    onDrag = { change, dragAmount ->
                        change.consume()
                        activeDragX += dragAmount.x
                        activeDragY += dragAmount.y
                        currentOnDrag(activeDragX, activeDragY)
                    },
                    onDragEnd = { currentOnDragEnd() },
                    onDragCancel = { currentOnDragEnd() },
                )
            },
        contentAlignment = Alignment.TopCenter,
    ) {
        Canvas(modifier = Modifier.size(22.dp)) {
            val radius = size.minDimension * 0.38f
            val centerX = if (isStartHandle) size.width * 0.58f else size.width * 0.42f
            val centerY = size.height * 0.58f
            val tipX = if (isStartHandle) centerX + radius else centerX - radius
            val tipY = 0f

            val path = Path().apply {
                moveTo(tipX, tipY)
                lineTo(centerX + radius, centerY)
                lineTo(centerX - radius, centerY)
                close()
            }
            drawPath(path = path, color = color)
            drawCircle(
                color = color,
                radius = radius,
                center = Offset(centerX, centerY),
            )
        }
    }
}

@Composable
private fun FloatingSelectionPill(
    selectionBounds: List<Pair<Offset, Size>>,
    overlayWidthPx: Int,
    overlayHeightPx: Int,
    activeFormats: Set<String>,
    onCut: () -> Unit,
    onCopy: () -> Unit,
    onPaste: () -> Unit,
    onToggleBold: () -> Unit,
    onToggleItalic: () -> Unit,
    onToggleUnderline: () -> Unit,
    onAddComment: () -> Unit,
) {
    val density = LocalDensity.current
    var pillWidthPx by remember { mutableIntStateOf(0) }
    var pillHeightPx by remember { mutableIntStateOf(0) }

    val minTop = selectionBounds.minOf { it.first.y }
    val maxBottom = selectionBounds.maxOf { it.first.y + it.second.height }
    val minLeft = selectionBounds.minOf { it.first.x }
    val maxRight = selectionBounds.maxOf { it.first.x + it.second.width }
    val centerX = (minLeft + maxRight) / 2f

    val marginPx = with(density) { 10.dp.toPx() }
    val handleClearancePx = with(density) { 44.dp.toPx() }

    val preferredAboveY = minTop - pillHeightPx - marginPx
    val targetY = if (preferredAboveY >= marginPx) {
        preferredAboveY
    } else {
        (maxBottom + handleClearancePx).coerceAtMost((overlayHeightPx - pillHeightPx - marginPx).coerceAtLeast(marginPx))
    }
    val maxAllowedX = (overlayWidthPx - pillWidthPx - marginPx).coerceAtLeast(marginPx)
    val targetX = (centerX - pillWidthPx / 2f).coerceIn(marginPx, maxAllowedX)

    Surface(
        shape = RoundedCornerShape(24.dp),
        tonalElevation = 6.dp,
        shadowElevation = 6.dp,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .offset { IntOffset(targetX.roundToInt(), targetY.roundToInt()) }
            .onSizeChanged { size ->
                pillWidthPx = size.width
                pillHeightPx = size.height
            },
    ) {
        Row(
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            PillLabelAction(label = "Cut", onClick = onCut)
            PillLabelAction(label = "Copy", onClick = onCopy)
            PillLabelAction(label = "Paste", onClick = onPaste)

            Spacer(
                modifier = Modifier
                    .padding(horizontal = 4.dp)
                    .width(1.dp)
                    .height(22.dp)
                    .background(MaterialTheme.colorScheme.outlineVariant),
            )

            IconButton(
                onClick = onToggleBold,
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.FormatBold,
                    contentDescription = "Bold",
                    tint = if ("text.bold" in activeFormats) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                    modifier = Modifier.size(18.dp),
                )
            }
            IconButton(
                onClick = onToggleItalic,
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.FormatItalic,
                    contentDescription = "Italic",
                    tint = if ("text.italic" in activeFormats) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                    modifier = Modifier.size(18.dp),
                )
            }
            IconButton(
                onClick = onToggleUnderline,
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.FormatUnderlined,
                    contentDescription = "Underline",
                    tint = if ("text.underline" in activeFormats) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                    modifier = Modifier.size(18.dp),
                )
            }
            IconButton(
                onClick = onAddComment,
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.AddComment,
                    contentDescription = "Comment",
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun PillLabelAction(
    label: String,
    onClick: () -> Unit,
) {
    TextButton(
        onClick = onClick,
        modifier = Modifier.heightIn(min = 36.dp),
    ) {
        Text(
            text = label,
            fontSize = 13.sp,
            lineHeight = 18.sp,
            fontWeight = FontWeight.Medium,
        )
    }
}

@Composable
private fun DocumentContextMenu(
    expanded: Boolean,
    snapshot: ContextMenuSnapshot,
    onDismiss: () -> Unit,
    onCut: () -> Unit,
    onCopy: () -> Unit,
    onPaste: (pasteMode: String) -> Unit,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onAddComment: () -> Unit,
    onEditComment: () -> Unit,
    onRemoveComment: () -> Unit,
    onApplySpellingSuggestion: (replacement: String) -> Unit,
    onIgnoreSpellingWord: (word: String) -> Unit,
    onAddSpellingWordToDictionary: (word: String) -> Unit,
    onApplyGrammarSuggestion: (issue: GrammarIssueSnapshot, replacement: String) -> Unit,
    onApplySynonym: (synonym: String) -> Unit,
    onAcceptChange: () -> Unit,
    onRejectChange: () -> Unit,
) {
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
    ) {
        if (!snapshot.spellingWord.isNullOrBlank()) {
            snapshot.suggestions.take(5).forEach { suggestion ->
                DropdownMenuItem(
                    text = {
                        Text(
                            text = suggestion,
                            fontWeight = FontWeight.SemiBold,
                            lineHeight = 20.sp,
                        )
                    },
                    onClick = {
                        onDismiss()
                        onApplySpellingSuggestion(suggestion)
                    },
                )
            }
            DropdownMenuItem(
                text = { Text("Ignore \"${snapshot.spellingWord}\"", lineHeight = 20.sp) },
                onClick = {
                    onDismiss()
                    onIgnoreSpellingWord(snapshot.spellingWord)
                },
            )
            DropdownMenuItem(
                text = { Text("Add to Dictionary", lineHeight = 20.sp) },
                onClick = {
                    onDismiss()
                    onAddSpellingWordToDictionary(snapshot.spellingWord)
                },
            )
            HorizontalDivider()
        }

        val grammar = snapshot.grammarIssue
        if (grammar != null) {
            if (grammar.message.isNotBlank()) {
                DropdownMenuItem(
                    text = {
                        Text(
                            text = grammar.message,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontSize = 12.sp,
                            lineHeight = 18.sp,
                        )
                    },
                    enabled = false,
                    onClick = {},
                )
            }
            grammar.suggestions.take(5).forEach { suggestion ->
                DropdownMenuItem(
                    text = {
                        Text(
                            text = "Fix: $suggestion",
                            fontWeight = FontWeight.SemiBold,
                            lineHeight = 20.sp,
                        )
                    },
                    onClick = {
                        onDismiss()
                        onApplyGrammarSuggestion(grammar, suggestion)
                    },
                )
            }
            HorizontalDivider()
        }

        val compliance = snapshot.complianceIssue
        if (compliance != null && compliance.message.isNotBlank()) {
            DropdownMenuItem(
                text = {
                    Text(
                        text = "${compliance.ruleTitle}: ${compliance.message}",
                        color = MaterialTheme.colorScheme.error,
                        fontSize = 12.sp,
                        lineHeight = 18.sp,
                    )
                },
                enabled = false,
                onClick = {},
            )
            HorizontalDivider()
        }

        if (!snapshot.synonymWord.isNullOrBlank() && snapshot.synonyms.isNotEmpty()) {
            snapshot.synonyms.take(4).forEach { synonym ->
                DropdownMenuItem(
                    text = { Text("Synonym: $synonym", lineHeight = 20.sp) },
                    onClick = {
                        onDismiss()
                        onApplySynonym(synonym)
                    },
                )
            }
            HorizontalDivider()
        }

        DropdownMenuItem(
            text = { Text("Cut", lineHeight = 20.sp) },
            leadingIcon = { Icon(Icons.Outlined.ContentCut, contentDescription = null) },
            enabled = snapshot.hasSelection,
            onClick = {
                onDismiss()
                onCut()
            },
        )
        DropdownMenuItem(
            text = { Text("Copy", lineHeight = 20.sp) },
            leadingIcon = { Icon(Icons.Outlined.ContentCopy, contentDescription = null) },
            enabled = snapshot.hasSelection,
            onClick = {
                onDismiss()
                onCopy()
            },
        )
        DropdownMenuItem(
            text = { Text("Paste", lineHeight = 20.sp) },
            leadingIcon = { Icon(Icons.Outlined.ContentPaste, contentDescription = null) },
            onClick = {
                onDismiss()
                onPaste(ClipboardModeHelper.DEFAULT)
            },
        )
        DropdownMenuItem(
            text = { Text("Paste Plain Text", lineHeight = 20.sp) },
            onClick = {
                onDismiss()
                onPaste(ClipboardModeHelper.PLAIN_TEXT)
            },
        )

        HorizontalDivider()

        DropdownMenuItem(
            text = { Text("Undo", lineHeight = 20.sp) },
            leadingIcon = { Icon(Icons.AutoMirrored.Outlined.Undo, contentDescription = null) },
            enabled = snapshot.canUndo,
            onClick = {
                onDismiss()
                onUndo()
            },
        )
        DropdownMenuItem(
            text = { Text("Redo", lineHeight = 20.sp) },
            leadingIcon = { Icon(Icons.AutoMirrored.Outlined.Redo, contentDescription = null) },
            enabled = snapshot.canRedo,
            onClick = {
                onDismiss()
                onRedo()
            },
        )

        if (snapshot.canAddComment || snapshot.canEditComment || snapshot.canRemoveComment) {
            HorizontalDivider()
            if (snapshot.canAddComment) {
                DropdownMenuItem(
                    text = { Text("Add Comment", lineHeight = 20.sp) },
                    leadingIcon = { Icon(Icons.Outlined.AddComment, contentDescription = null) },
                    onClick = {
                        onDismiss()
                        onAddComment()
                    },
                )
            }
            if (snapshot.canEditComment) {
                DropdownMenuItem(
                    text = { Text("Edit Comment", lineHeight = 20.sp) },
                    onClick = {
                        onDismiss()
                        onEditComment()
                    },
                )
            }
            if (snapshot.canRemoveComment) {
                DropdownMenuItem(
                    text = { Text("Delete Comment", lineHeight = 20.sp) },
                    onClick = {
                        onDismiss()
                        onRemoveComment()
                    },
                )
            }
        }

        if (snapshot.canAcceptChange || snapshot.canRejectChange) {
            HorizontalDivider()
            if (snapshot.canAcceptChange) {
                DropdownMenuItem(
                    text = { Text("Accept Change", lineHeight = 20.sp) },
                    leadingIcon = { Icon(Icons.Outlined.Check, contentDescription = null) },
                    onClick = {
                        onDismiss()
                        onAcceptChange()
                    },
                )
            }
            if (snapshot.canRejectChange) {
                DropdownMenuItem(
                    text = { Text("Reject Change", lineHeight = 20.sp) },
                    leadingIcon = { Icon(Icons.Outlined.Close, contentDescription = null) },
                    onClick = {
                        onDismiss()
                        onRejectChange()
                    },
                )
            }
        }
    }
}
