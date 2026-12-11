package dev.rocx.a11y

import android.graphics.Rect
import android.os.Bundle
import android.view.View
import android.view.accessibility.AccessibilityEvent
import androidx.core.view.accessibility.AccessibilityNodeInfoCompat
import androidx.customview.widget.ExploreByTouchHelper
import kotlin.math.roundToInt

/**
 * Flattened TalkBack virtual accessibility node projected from `doc.accessibilityTreeJson(pageIndex)`.
 */
data class A11yVirtualNode(
    val id: Int,
    val role: String,
    val text: String,
    val leftPt: Float,
    val topPt: Float,
    val rightPt: Float,
    val bottomPt: Float,
    val level: Int? = null,
    val paragraphId: Long? = null,
)

/**
 * Parsed page metadata and flattened virtual nodes from `accessibilityTreeJson`.
 */
data class A11yPageTree(
    val pageIndex: Int,
    val pageWidthPt: Float,
    val pageHeightPt: Float,
    val nodes: List<A11yVirtualNode>,
)

/**
 * Pure Kotlin integer pixel rectangle for unit-testable point-to-pixel conversion.
 */
data class A11yPixelBounds(
    val left: Int,
    val top: Int,
    val right: Int,
    val bottom: Int,
) {
    fun contains(x: Float, y: Float): Boolean =
        x >= left.toFloat() && x <= right.toFloat() && y >= top.toFloat() && y <= bottom.toFloat()
}

/**
 * Pure Kotlin parser and coordinate mapper for `AndroidDocumentHandle.accessibilityTreeJson(pageIndex)`.
 * Uses a self-contained JSON reader so JVM unit tests execute without Android `org.json` stubs.
 */
object A11yTreeParser {
    private const val MAX_TREE_DEPTH = 128

    /**
     * Parses and flattens [treeJson] into reading-order [A11yVirtualNode] entries.
     */
    fun parse(treeJson: String): A11yPageTree {
        if (treeJson.isBlank()) {
            return A11yPageTree(pageIndex = 0, pageWidthPt = 0f, pageHeightPt = 0f, nodes = emptyList())
        }
        val root = JsonReader(treeJson).parseValue() as? Map<*, *>
            ?: return A11yPageTree(pageIndex = 0, pageWidthPt = 0f, pageHeightPt = 0f, nodes = emptyList())

        val pageIndex = (root["pageIndex"] as? Number)?.toInt() ?: 0
        val pageWidthPt = (root["pageWidthPt"] as? Number)?.toFloat() ?: 0f
        val pageHeightPt = (root["pageHeightPt"] as? Number)?.toFloat() ?: 0f
        val rawNodes = root["nodes"] as? List<*> ?: emptyList<Any?>()

        val flattened = mutableListOf<A11yVirtualNode>()
        val usedIds = HashSet<Int>()
        for (item in rawNodes) {
            flattenNode(
                raw = item,
                depth = 0,
                usedIds = usedIds,
                out = flattened,
            )
        }

        return A11yPageTree(
            pageIndex = pageIndex,
            pageWidthPt = pageWidthPt,
            pageHeightPt = pageHeightPt,
            nodes = flattened,
        )
    }

    /**
     * Converts a node's typographic point bounds into view-relative pixel bounds.
     */
    fun ptBoundsToViewRect(
        node: A11yVirtualNode,
        scaleX: Float,
        scaleY: Float,
        offsetXPx: Float = 0f,
        offsetYPx: Float = 0f,
    ): A11yPixelBounds {
        val sx = if (scaleX.isFinite() && scaleX > 0f) scaleX else 1f
        val sy = if (scaleY.isFinite() && scaleY > 0f) scaleY else 1f
        val ox = if (offsetXPx.isFinite()) offsetXPx else 0f
        val oy = if (offsetYPx.isFinite()) offsetYPx else 0f

        val left = (node.leftPt * sx + ox).roundToInt()
        val top = (node.topPt * sy + oy).roundToInt()
        val rawRight = (node.rightPt * sx + ox).roundToInt()
        val rawBottom = (node.bottomPt * sy + oy).roundToInt()

        return A11yPixelBounds(
            left = left,
            top = top,
            right = rawRight.coerceAtLeast(left + 1),
            bottom = rawBottom.coerceAtLeast(top + 1),
        )
    }

    /**
     * Human-readable TalkBack role description for a flattened [A11yVirtualNode].
     */
    fun roleDescriptionFor(node: A11yVirtualNode): String = when (node.role) {
        "heading" -> node.level?.let { "Heading level $it" } ?: "Heading"
        "list_item" -> "List item"
        "table" -> "Table"
        "row" -> "Table row"
        "cell" -> "Table cell"
        "link" -> "Link"
        "image" -> "Image"
        "paragraph" -> "Paragraph"
        else -> node.role.replace('_', ' ').replaceFirstChar { it.uppercase() }
    }

    private fun flattenNode(
        raw: Any?,
        depth: Int,
        usedIds: MutableSet<Int>,
        out: MutableList<A11yVirtualNode>,
    ) {
        if (depth > MAX_TREE_DEPTH) return
        val map = raw as? Map<*, *> ?: return

        val rawId = (map["id"] as? Number)?.toLong() ?: (out.size + 1).toLong()
        var safeId = (rawId and 0x7FFF_FFFFL).toInt().coerceAtLeast(1)
        while (!usedIds.add(safeId)) {
            safeId = if (safeId == Int.MAX_VALUE) 1 else safeId + 1
        }

        val role = (map["role"] as? String)?.trim().orEmpty().ifEmpty { "paragraph" }
        val level = (map["level"] as? Number)?.toInt()
        val paragraphId = (map["paragraphId"] as? Number)?.toLong()
        val text = resolveNodeText(map, role)
        val (leftPt, topPt, rightPt, bottomPt) = parseBoundsPt(map["boundsPt"] as? Map<*, *>)

        // Skip purely structural table row wrappers if they have no own text and carry cell children;
        // emit tables, cells, headings, paragraphs, list items, links, and images.
        val children = map["children"] as? List<*> ?: emptyList<Any?>()
        if (role != "row" || text.isNotEmpty() || children.isEmpty()) {
            out.add(
                A11yVirtualNode(
                    id = safeId,
                    role = role,
                    text = text,
                    leftPt = leftPt,
                    topPt = topPt,
                    rightPt = rightPt,
                    bottomPt = bottomPt,
                    level = level,
                    paragraphId = paragraphId,
                ),
            )
        }

        for (child in children) {
            flattenNode(
                raw = child,
                depth = depth + 1,
                usedIds = usedIds,
                out = out,
            )
        }
    }

    private fun resolveNodeText(map: Map<*, *>, role: String): String {
        val explicit = (map["text"] as? String)?.trim()
        if (!explicit.isNullOrEmpty()) return explicit
        return when (role) {
            "table" -> {
                val rows = (map["rowCount"] as? Number)?.toInt() ?: 0
                val cols = (map["colCount"] as? Number)?.toInt() ?: 0
                if (rows > 0 && cols > 0) "Table $rows by $cols" else "Table"
            }
            "cell" -> {
                val rowIdx = (map["rowIndex"] as? Number)?.toInt()
                val colIdx = (map["colIndex"] as? Number)?.toInt()
                if (rowIdx != null && colIdx != null) {
                    "Row ${rowIdx + 1}, Column ${colIdx + 1}"
                } else {
                    "Table cell"
                }
            }
            else -> ""
        }
    }

    private data class FloatRect(
        val left: Float,
        val top: Float,
        val right: Float,
        val bottom: Float,
    )

    private fun parseBoundsPt(bounds: Map<*, *>?): FloatRect {
        if (bounds == null) return FloatRect(0f, 0f, 1f, 1f)
        val left = (bounds["leftPt"] as? Number)?.toFloat()
            ?: (bounds["left"] as? Number)?.toFloat()
            ?: 0f
        val top = (bounds["topPt"] as? Number)?.toFloat()
            ?: (bounds["top"] as? Number)?.toFloat()
            ?: 0f

        val right = (bounds["right"] as? Number)?.toFloat()
            ?: (bounds["rightPt"] as? Number)?.toFloat()
            ?: (left + ((bounds["widthPt"] as? Number)?.toFloat() ?: 1f))
        val bottom = (bounds["bottom"] as? Number)?.toFloat()
            ?: (bounds["bottomPt"] as? Number)?.toFloat()
            ?: (top + ((bounds["heightPt"] as? Number)?.toFloat() ?: 1f))

        return FloatRect(
            left = left,
            top = top,
            right = right.coerceAtLeast(left),
            bottom = bottom.coerceAtLeast(top),
        )
    }

    private class JsonReader(private val input: String) {
        private var pos = 0

        fun parseValue(): Any? {
            skipWhitespace()
            if (pos >= input.length) return null
            return when (val ch = input[pos]) {
                '{' -> parseObject()
                '[' -> parseArray()
                '"' -> parseString()
                't', 'f' -> parseBoolean()
                'n' -> parseNull()
                '-', in '0'..'9' -> parseNumber()
                else -> throw IllegalArgumentException("Unexpected JSON char `$ch` at $pos")
            }
        }

        private fun parseObject(): Map<String, Any?> {
            pos++ // '{'
            val map = LinkedHashMap<String, Any?>()
            skipWhitespace()
            if (pos < input.length && input[pos] == '}') {
                pos++
                return map
            }
            while (pos < input.length) {
                skipWhitespace()
                val key = parseString()
                skipWhitespace()
                if (pos >= input.length || input[pos] != ':') {
                    throw IllegalArgumentException("Expected `:` after key `$key` at $pos")
                }
                pos++
                val value = parseValue()
                map[key] = value
                skipWhitespace()
                if (pos < input.length && input[pos] == ',') {
                    pos++
                    continue
                }
                if (pos < input.length && input[pos] == '}') {
                    pos++
                    return map
                }
                break
            }
            return map
        }

        private fun parseArray(): List<Any?> {
            pos++ // '['
            val list = ArrayList<Any?>()
            skipWhitespace()
            if (pos < input.length && input[pos] == ']') {
                pos++
                return list
            }
            while (pos < input.length) {
                list.add(parseValue())
                skipWhitespace()
                if (pos < input.length && input[pos] == ',') {
                    pos++
                    continue
                }
                if (pos < input.length && input[pos] == ']') {
                    pos++
                    return list
                }
                break
            }
            return list
        }

        private fun parseString(): String {
            if (pos >= input.length || input[pos] != '"') {
                throw IllegalArgumentException("Expected `\"` at $pos")
            }
            pos++
            val sb = StringBuilder()
            while (pos < input.length) {
                val ch = input[pos++]
                when (ch) {
                    '"' -> return sb.toString()
                    '\\' -> {
                        if (pos >= input.length) break
                        when (val esc = input[pos++]) {
                            '"', '\\', '/' -> sb.append(esc)
                            'b' -> sb.append('\b')
                            'f' -> sb.append('\u000C')
                            'n' -> sb.append('\n')
                            'r' -> sb.append('\r')
                            't' -> sb.append('\t')
                            'u' -> {
                                if (pos + 4 <= input.length) {
                                    val hex = input.substring(pos, pos + 4)
                                    val code = hex.toIntOrNull(16) ?: 0
                                    sb.append(code.toChar())
                                    pos += 4
                                }
                            }
                            else -> sb.append(esc)
                        }
                    }
                    else -> sb.append(ch)
                }
            }
            return sb.toString()
        }

        private fun parseBoolean(): Boolean {
            return if (input.startsWith("true", pos)) {
                pos += 4
                true
            } else if (input.startsWith("false", pos)) {
                pos += 5
                false
            } else {
                throw IllegalArgumentException("Invalid boolean at $pos")
            }
        }

        private fun parseNull(): Any? {
            if (input.startsWith("null", pos)) {
                pos += 4
                return null
            }
            throw IllegalArgumentException("Invalid null at $pos")
        }

        private fun parseNumber(): Number {
            val start = pos
            while (pos < input.length) {
                val ch = input[pos]
                if (ch in '0'..'9' || ch == '-' || ch == '+' || ch == '.' || ch == 'e' || ch == 'E') {
                    pos++
                } else {
                    break
                }
            }
            val token = input.substring(start, pos)
            return if (token.contains('.') || token.contains('e') || token.contains('E')) {
                token.toDoubleOrNull() ?: 0.0
            } else {
                token.toLongOrNull() ?: 0L
            }
        }

        private fun skipWhitespace() {
            while (pos < input.length && input[pos].isWhitespace()) {
                pos++
            }
        }
    }
}

/**
 * [ExploreByTouchHelper] exposing Rocx document headings, paragraphs, lists, tables, cells,
 * links, and images to Android TalkBack and Switch Access.
 */
class DocumentAccessibilityDelegate(
    view: View,
    private val onNodeActivated: ((A11yVirtualNode) -> Unit)? = null,
) : ExploreByTouchHelper(view) {

    @Volatile
    private var virtualNodes: List<A11yVirtualNode> = emptyList()

    @Volatile
    private var scaleX: Float = 1f

    @Volatile
    private var scaleY: Float = 1f

    @Volatile
    private var offsetXPx: Float = 0f

    @Volatile
    private var offsetYPx: Float = 0f

    /**
     * Parses `doc.accessibilityTreeJson(pageIndex)` and refreshes the TalkBack virtual view tree.
     */
    fun updateFromJson(
        treeJson: String,
        scaleX: Float,
        scaleY: Float,
        offsetXPx: Float = 0f,
        offsetYPx: Float = 0f,
    ) {
        val parsed = runCatching { A11yTreeParser.parse(treeJson) }
            .getOrElse { A11yPageTree(0, 0f, 0f, emptyList()) }
        updateNodes(parsed.nodes, scaleX, scaleY, offsetXPx, offsetYPx)
    }

    /**
     * Replaces the current virtual nodes and invalidates the accessibility root.
     */
    fun updateNodes(
        nodes: List<A11yVirtualNode>,
        scaleX: Float,
        scaleY: Float,
        offsetXPx: Float = 0f,
        offsetYPx: Float = 0f,
    ) {
        this.virtualNodes = nodes
        this.scaleX = scaleX
        this.scaleY = scaleY
        this.offsetXPx = offsetXPx
        this.offsetYPx = offsetYPx
        invalidateRoot()
    }

    override fun getVirtualViewAt(x: Float, y: Float): Int {
        val snapshot = virtualNodes
        val sx = scaleX
        val sy = scaleY
        val ox = offsetXPx
        val oy = offsetYPx

        // Traverse in reverse order so nested leaf nodes (links, inline images, cell paragraphs)
        // win hit-testing over their enclosing containers.
        for (idx in snapshot.indices.reversed()) {
            val vNode = snapshot[idx]
            val bounds = A11yTreeParser.ptBoundsToViewRect(vNode, sx, sy, ox, oy)
            if (bounds.contains(x, y)) {
                return vNode.id
            }
        }
        return INVALID_ID
    }

    override fun getVisibleVirtualViews(virtualViewIds: MutableList<Int>) {
        for (vNode in virtualNodes) {
            virtualViewIds.add(vNode.id)
        }
    }

    @Suppress("DEPRECATION")
    override fun onPopulateNodeForVirtualView(
        virtualViewId: Int,
        node: AccessibilityNodeInfoCompat,
    ) {
        val vNode = virtualNodes.firstOrNull { it.id == virtualViewId }
        if (vNode == null) {
            node.text = ""
            node.setBoundsInParent(Rect(0, 0, 1, 1))
            return
        }

        val roleDesc = A11yTreeParser.roleDescriptionFor(vNode)
        node.isHeading = vNode.role == "heading"
        node.roleDescription = roleDesc
        node.text = vNode.text.ifEmpty { roleDesc }
        node.isFocusable = true
        node.addAction(AccessibilityNodeInfoCompat.ACTION_CLICK)

        val px = A11yTreeParser.ptBoundsToViewRect(vNode, scaleX, scaleY, offsetXPx, offsetYPx)
        node.setBoundsInParent(Rect(px.left, px.top, px.right, px.bottom))
    }

    override fun onPerformActionForVirtualView(
        virtualViewId: Int,
        action: Int,
        arguments: Bundle?,
    ): Boolean {
        if (action == AccessibilityNodeInfoCompat.ACTION_CLICK) {
            val vNode = virtualNodes.firstOrNull { it.id == virtualViewId } ?: return false
            onNodeActivated?.invoke(vNode)
            sendEventForVirtualView(virtualViewId, AccessibilityEvent.TYPE_VIEW_CLICKED)
            return true
        }
        return false
    }
}
