package dev.rocx.panes

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Comment
import androidx.compose.material.icons.automirrored.outlined.Notes
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.History
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Palette
import androidx.compose.material.icons.outlined.RateReview
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Style
import androidx.compose.material.icons.outlined.TableChart
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.ui.AscenderSafeText

/**
 * All 8 side panes supported by `crates/rocx-android-ffi/src/chrome_bridge.rs`.
 */
enum class SidePaneKind(
    val paneId: String,
    val title: String,
    val shortLabel: String,
) {
    NAVIGATION("navigation", "Navigation", "Nav"),
    STYLES("styles", "Styles", "Styles"),
    STYLE_INSPECTOR("style_inspector", "Style Inspector", "Inspector"),
    COMMENTS("comments", "Comments", "Comments"),
    REVIEWING("reviewing", "Reviewing", "Review"),
    VERSION_HISTORY("version_history", "Version History", "Versions"),
    IMAGE_SETTINGS("image_settings", "Image Settings", "Image"),
    TABLE_SETTINGS("table_settings", "Table Settings", "Table"),
    ;

    companion object {
        fun fromPaneId(paneId: String): SidePaneKind? =
            entries.firstOrNull { it.paneId.equals(paneId.trim(), ignoreCase = true) }
    }
}

fun iconForSidePane(kind: SidePaneKind): ImageVector = when (kind) {
    SidePaneKind.NAVIGATION -> Icons.AutoMirrored.Outlined.Notes
    SidePaneKind.STYLES -> Icons.Outlined.Palette
    SidePaneKind.STYLE_INSPECTOR -> Icons.Outlined.Style
    SidePaneKind.COMMENTS -> Icons.AutoMirrored.Outlined.Comment
    SidePaneKind.REVIEWING -> Icons.Outlined.RateReview
    SidePaneKind.VERSION_HISTORY -> Icons.Outlined.History
    SidePaneKind.IMAGE_SETTINGS -> Icons.Outlined.Image
    SidePaneKind.TABLE_SETTINGS -> Icons.Outlined.TableChart
}

// ---------------------------------------------------------------------------
// Typed Side-Pane Snapshot Models
// ---------------------------------------------------------------------------

data class NavigationHeadingItem(
    val title: String,
    val level: Int,
    val pageIndex: Int,
    val pageNumber: Int,
    val targetParagraphId: Long,
)

data class NavigationPaneSnapshot(
    val totalPages: Int,
    val headings: List<NavigationHeadingItem>,
)

data class StyleGalleryItem(
    val styleId: String,
    val name: String,
    val kind: String,
)

data class StylesPaneSnapshot(
    val activeParagraphStyleId: String,
    val activeCharacterStyleId: String?,
    val styles: List<StyleGalleryItem>,
)

data class StyleInspectorSnapshot(
    val paragraphStyleId: String,
    val paragraphStyleName: String?,
    val characterStyleId: String?,
    val inheritanceChain: List<String>,
    val directParagraphOverrides: List<String>,
    val directRunOverrides: List<String>,
    val hasDirectFormatting: Boolean,
)

data class CommentReplyItem(
    val id: String,
    val author: String,
    val date: String,
    val text: String,
)

data class CommentThreadItem(
    val id: String,
    val author: String,
    val date: String,
    val text: String,
    val resolved: Boolean,
    val anchorPage: Int?,
    val replies: List<CommentReplyItem>,
)

data class CommentsPaneSnapshot(
    val activeCommentId: String?,
    val showComments: Boolean,
    val canAddComment: Boolean,
    val threads: List<CommentThreadItem>,
)

data class RevisionGroupItem(
    val groupId: Long,
    val kind: String,
    val author: String,
    val date: String,
    val locked: Boolean,
    val atomCount: Int,
    val summary: String,
)

data class ReviewingPaneSnapshot(
    val trackChanges: Boolean,
    val markupMode: String,
    val showInsertionsAndDeletions: Boolean,
    val showFormatting: Boolean,
    val showComments: Boolean,
    val groups: List<RevisionGroupItem>,
)

data class VersionEntryItem(
    val versionId: String,
    val kind: String,
    val pinned: Boolean,
    val label: String?,
    val author: String,
    val createdEpochSecs: Long,
    val byteLen: Long,
)

data class VersionHistorySnapshot(
    val hasVersionStore: Boolean,
    val canSaveNamed: Boolean,
    val canRestoreIntoCurrent: Boolean,
    val disabledReason: String?,
    val versions: List<VersionEntryItem>,
)

data class ImageCropSnapshot(
    val left: Int,
    val top: Int,
    val right: Int,
    val bottom: Int,
)

data class ImageSettingsSnapshot(
    val hasSelection: Boolean,
    val drawingId: Long?,
    val widthEmu: Long,
    val heightEmu: Long,
    val wrapStyle: String,
    val rotation60k: Int,
    val flipH: Boolean,
    val flipV: Boolean,
    val opacityPct: Int,
    val crop: ImageCropSnapshot,
    val altText: String,
    val decorative: Boolean,
)

data class TableStyleOption(
    val styleId: String,
    val name: String,
)

data class TableSettingsSnapshot(
    val hasSelection: Boolean,
    val tableId: Long?,
    val rowId: Long?,
    val cellId: Long?,
    val colIndex: Int,
    val colCount: Int,
    val styleId: String?,
    val autoFit: Boolean,
    val rowHeightTwips: Int?,
    val colWidthTwips: Int?,
    val repeatHeaderRow: Boolean,
    val cellVAlign: String,
    val cellFillHex: String,
    val tableStyles: List<TableStyleOption>,
)

// ---------------------------------------------------------------------------
// Zero-dependency Pure-Kotlin JSON Parser & Escaper (JVM + Android safe)
// ---------------------------------------------------------------------------

internal sealed interface JsonNode {
    data class Obj(val entries: Map<String, JsonNode>) : JsonNode
    data class Arr(val items: List<JsonNode>) : JsonNode
    data class Str(val value: String) : JsonNode
    data class Num(val raw: String) : JsonNode
    data class Bool(val value: Boolean) : JsonNode
    data object Null : JsonNode
}

internal fun JsonNode.asObj(): JsonNode.Obj? = this as? JsonNode.Obj
internal fun JsonNode.asArr(): JsonNode.Arr? = this as? JsonNode.Arr
internal fun JsonNode.asStr(): String? = (this as? JsonNode.Str)?.value
internal fun JsonNode.asBool(): Boolean? = (this as? JsonNode.Bool)?.value
internal fun JsonNode.asLong(): Long? = (this as? JsonNode.Num)?.raw?.toDoubleOrNull()?.toLong()
internal fun JsonNode.asInt(): Int? = (this as? JsonNode.Num)?.raw?.toDoubleOrNull()?.toInt()

internal fun JsonNode.Obj.str(key: String): String? = entries[key]?.asStr()
internal fun JsonNode.Obj.bool(key: String): Boolean? = entries[key]?.asBool()
internal fun JsonNode.Obj.int(key: String): Int? = entries[key]?.asInt()
internal fun JsonNode.Obj.long(key: String): Long? = entries[key]?.asLong()
internal fun JsonNode.Obj.obj(key: String): JsonNode.Obj? = entries[key]?.asObj()
internal fun JsonNode.Obj.arr(key: String): List<JsonNode> = entries[key]?.asArr()?.items ?: emptyList()
internal fun JsonNode.Obj.stringList(key: String): List<String> = arr(key).mapNotNull { it.asStr() }

internal class JsonLiteParser(private val input: String) {
    private var pos = 0

    fun parse(): JsonNode {
        skipWhitespace()
        val node = parseValue(depth = 0)
        skipWhitespace()
        return node
    }

    private fun parseValue(depth: Int): JsonNode {
        if (depth > 64) error("JSON nesting limit exceeded")
        skipWhitespace()
        if (pos >= input.length) error("Unexpected end of JSON")
        return when (val ch = input[pos]) {
            '{' -> parseObject(depth + 1)
            '[' -> parseArray(depth + 1)
            '"' -> JsonNode.Str(parseString())
            't', 'f' -> parseBoolean()
            'n' -> parseNull()
            '-', in '0'..'9' -> parseNumber()
            else -> error("Unexpected JSON character '$ch' at $pos")
        }
    }

    private fun parseObject(depth: Int): JsonNode.Obj {
        pos++ // '{'
        val map = LinkedHashMap<String, JsonNode>()
        skipWhitespace()
        if (pos < input.length && input[pos] == '}') {
            pos++
            return JsonNode.Obj(map)
        }
        while (pos < input.length) {
            skipWhitespace()
            if (pos >= input.length || input[pos] != '"') error("Expected string key at $pos")
            val key = parseString()
            skipWhitespace()
            if (pos >= input.length || input[pos] != ':') error("Expected ':' at $pos")
            pos++
            val value = parseValue(depth)
            map[key] = value
            skipWhitespace()
            if (pos >= input.length) break
            when (input[pos]) {
                ',' -> pos++
                '}' -> {
                    pos++
                    return JsonNode.Obj(map)
                }
                else -> error("Expected ',' or '}' at $pos")
            }
        }
        error("Unterminated JSON object")
    }

    private fun parseArray(depth: Int): JsonNode.Arr {
        pos++ // '['
        val list = ArrayList<JsonNode>()
        skipWhitespace()
        if (pos < input.length && input[pos] == ']') {
            pos++
            return JsonNode.Arr(list)
        }
        while (pos < input.length) {
            list.add(parseValue(depth))
            skipWhitespace()
            if (pos >= input.length) break
            when (input[pos]) {
                ',' -> pos++
                ']' -> {
                    pos++
                    return JsonNode.Arr(list)
                }
                else -> error("Expected ',' or ']' at $pos")
            }
        }
        error("Unterminated JSON array")
    }

    private fun parseString(): String {
        pos++ // '"'
        val sb = StringBuilder()
        while (pos < input.length) {
            val ch = input[pos++]
            when (ch) {
                '"' -> return sb.toString()
                '\\' -> {
                    if (pos >= input.length) error("Unterminated escape")
                    when (val esc = input[pos++]) {
                        '"' -> sb.append('"')
                        '\\' -> sb.append('\\')
                        '/' -> sb.append('/')
                        'b' -> sb.append('\b')
                        'f' -> sb.append('\u000C')
                        'n' -> sb.append('\n')
                        'r' -> sb.append('\r')
                        't' -> sb.append('\t')
                        'u' -> {
                            if (pos + 4 > input.length) error("Invalid unicode escape")
                            val hex = input.substring(pos, pos + 4)
                            sb.append(hex.toInt(16).toChar())
                            pos += 4
                        }
                        else -> sb.append(esc)
                    }
                }
                else -> sb.append(ch)
            }
        }
        error("Unterminated string")
    }

    private fun parseBoolean(): JsonNode.Bool {
        return if (input.startsWith("true", pos)) {
            pos += 4
            JsonNode.Bool(true)
        } else if (input.startsWith("false", pos)) {
            pos += 5
            JsonNode.Bool(false)
        } else {
            error("Invalid boolean at $pos")
        }
    }

    private fun parseNull(): JsonNode.Null {
        if (input.startsWith("null", pos)) {
            pos += 4
            return JsonNode.Null
        }
        error("Invalid null at $pos")
    }

    private fun parseNumber(): JsonNode.Num {
        val start = pos
        while (pos < input.length && input[pos] in "0123456789+-.eE") {
            pos++
        }
        return JsonNode.Num(input.substring(start, pos))
    }

    private fun skipWhitespace() {
        while (pos < input.length && input[pos].isWhitespace()) {
            pos++
        }
    }
}

/**
 * Formats [raw] as a double-quoted JSON string literal safe for `executeCommand` payloads.
 */
fun jsonQuote(raw: String): String = buildString(raw.length + 2) {
    append('"')
    for (ch in raw) {
        when (ch) {
            '"' -> append("\\\"")
            '\\' -> append("\\\\")
            '\b' -> append("\\b")
            '\u000C' -> append("\\f")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            '\t' -> append("\\t")
            else -> if (ch.code < 0x20) {
                append("\\u")
                append(ch.code.toString(16).padStart(4, '0'))
            } else {
                append(ch)
            }
        }
    }
    append('"')
}

/**
 * Parses `sidePaneSnapshotJson` payloads emitted by `chrome_bridge.rs` into typed models.
 */
object SidePaneSnapshotParser {
    private fun parseObject(rawJson: String): JsonNode.Obj? =
        runCatching { JsonLiteParser(rawJson).parse().asObj() }.getOrNull()

    fun parseNavigation(rawJson: String): NavigationPaneSnapshot {
        val obj = parseObject(rawJson) ?: return NavigationPaneSnapshot(1, emptyList())
        val headings = obj.arr("headings").mapNotNull { item ->
            val h = item.asObj() ?: return@mapNotNull null
            NavigationHeadingItem(
                title = h.str("title").orEmpty(),
                level = h.int("level") ?: 1,
                pageIndex = h.int("pageIndex") ?: 0,
                pageNumber = h.int("pageNumber") ?: 1,
                targetParagraphId = h.long("targetParagraphId") ?: 0L,
            )
        }
        return NavigationPaneSnapshot(
            totalPages = (obj.int("totalPages") ?: 1).coerceAtLeast(1),
            headings = headings,
        )
    }

    fun parseStyles(rawJson: String): StylesPaneSnapshot {
        val obj = parseObject(rawJson) ?: return StylesPaneSnapshot("Normal", null, emptyList())
        val styles = obj.arr("styles").mapNotNull { item ->
            val s = item.asObj() ?: return@mapNotNull null
            val styleId = s.str("styleId") ?: s.str("style_id") ?: return@mapNotNull null
            val name = s.str("name")?.takeIf { it.isNotBlank() } ?: styleId
            val kind = s.str("kind") ?: "paragraph"
            StyleGalleryItem(styleId = styleId, name = name, kind = kind)
        }
        return StylesPaneSnapshot(
            activeParagraphStyleId = obj.str("activeParagraphStyleId") ?: "Normal",
            activeCharacterStyleId = obj.str("activeCharacterStyleId"),
            styles = styles,
        )
    }

    fun parseStyleInspector(rawJson: String): StyleInspectorSnapshot {
        val obj = parseObject(rawJson) ?: return StyleInspectorSnapshot(
            paragraphStyleId = "Normal",
            paragraphStyleName = "Normal",
            characterStyleId = null,
            inheritanceChain = emptyList(),
            directParagraphOverrides = emptyList(),
            directRunOverrides = emptyList(),
            hasDirectFormatting = false,
        )
        return StyleInspectorSnapshot(
            paragraphStyleId = obj.str("paragraphStyleId") ?: "Normal",
            paragraphStyleName = obj.str("paragraphStyleName"),
            characterStyleId = obj.str("characterStyleId"),
            inheritanceChain = obj.stringList("inheritanceChain"),
            directParagraphOverrides = obj.stringList("directParagraphOverrides"),
            directRunOverrides = obj.stringList("directRunOverrides"),
            hasDirectFormatting = obj.bool("hasDirectFormatting") ?: false,
        )
    }

    fun parseComments(rawJson: String): CommentsPaneSnapshot {
        val obj = parseObject(rawJson) ?: return CommentsPaneSnapshot(null, true, false, emptyList())
        val threads = obj.arr("threads").mapNotNull { item ->
            val t = item.asObj() ?: return@mapNotNull null
            val id = t.str("id") ?: return@mapNotNull null
            val replies = t.arr("replies").mapNotNull { rNode ->
                val r = rNode.asObj() ?: return@mapNotNull null
                CommentReplyItem(
                    id = r.str("id") ?: return@mapNotNull null,
                    author = r.str("author").orEmpty(),
                    date = r.str("date").orEmpty(),
                    text = r.str("text").orEmpty(),
                )
            }
            CommentThreadItem(
                id = id,
                author = t.str("author").orEmpty(),
                date = t.str("date").orEmpty(),
                text = t.str("text").orEmpty(),
                resolved = t.bool("resolved") ?: false,
                anchorPage = t.int("anchorPage"),
                replies = replies,
            )
        }
        return CommentsPaneSnapshot(
            activeCommentId = obj.str("activeCommentId"),
            showComments = obj.bool("showComments") ?: true,
            canAddComment = obj.bool("canAddComment") ?: false,
            threads = threads,
        )
    }

    fun parseReviewing(rawJson: String): ReviewingPaneSnapshot {
        val obj = parseObject(rawJson) ?: return ReviewingPaneSnapshot(
            trackChanges = false,
            markupMode = "simpleMarkup",
            showInsertionsAndDeletions = true,
            showFormatting = true,
            showComments = true,
            groups = emptyList(),
        )
        val groups = obj.arr("groups").mapNotNull { item ->
            val g = item.asObj() ?: return@mapNotNull null
            RevisionGroupItem(
                groupId = g.long("groupId") ?: return@mapNotNull null,
                kind = g.str("kind").orEmpty(),
                author = g.str("author").orEmpty(),
                date = g.str("date").orEmpty(),
                locked = g.bool("locked") ?: false,
                atomCount = g.int("atomCount") ?: 1,
                summary = g.str("summary").orEmpty(),
            )
        }
        return ReviewingPaneSnapshot(
            trackChanges = obj.bool("trackChanges") ?: false,
            markupMode = obj.str("markupMode") ?: "simpleMarkup",
            showInsertionsAndDeletions = obj.bool("showInsertionsAndDeletions") ?: true,
            showFormatting = obj.bool("showFormatting") ?: true,
            showComments = obj.bool("showComments") ?: true,
            groups = groups,
        )
    }

    fun parseVersionHistory(rawJson: String): VersionHistorySnapshot {
        val obj = parseObject(rawJson) ?: return VersionHistorySnapshot(
            hasVersionStore = false,
            canSaveNamed = false,
            canRestoreIntoCurrent = false,
            disabledReason = null,
            versions = emptyList(),
        )
        val versions = obj.arr("versions").mapNotNull { item ->
            val v = item.asObj() ?: return@mapNotNull null
            VersionEntryItem(
                versionId = v.str("versionId") ?: return@mapNotNull null,
                kind = v.str("kind") ?: "autoSave",
                pinned = v.bool("pinned") ?: false,
                label = v.str("label"),
                author = v.str("author").orEmpty(),
                createdEpochSecs = v.long("createdEpochSecs") ?: 0L,
                byteLen = v.long("byteLen") ?: 0L,
            )
        }
        return VersionHistorySnapshot(
            hasVersionStore = obj.bool("hasVersionStore") ?: false,
            canSaveNamed = obj.bool("canSaveNamed") ?: false,
            canRestoreIntoCurrent = obj.bool("canRestoreIntoCurrent") ?: false,
            disabledReason = obj.str("disabledReason"),
            versions = versions,
        )
    }

    fun parseImageSettings(rawJson: String): ImageSettingsSnapshot {
        val empty = ImageSettingsSnapshot(
            hasSelection = false,
            drawingId = null,
            widthEmu = 0L,
            heightEmu = 0L,
            wrapStyle = "inline",
            rotation60k = 0,
            flipH = false,
            flipV = false,
            opacityPct = 100,
            crop = ImageCropSnapshot(0, 0, 0, 0),
            altText = "",
            decorative = false,
        )
        val obj = parseObject(rawJson) ?: return empty
        val hasSelection = obj.bool("hasSelection") ?: false
        if (!hasSelection) return empty
        val cropObj = obj.obj("crop")
        return ImageSettingsSnapshot(
            hasSelection = true,
            drawingId = obj.long("drawingId"),
            widthEmu = obj.long("widthEmu") ?: 0L,
            heightEmu = obj.long("heightEmu") ?: 0L,
            wrapStyle = obj.str("wrapStyle") ?: "inline",
            rotation60k = obj.int("rotation60k") ?: 0,
            flipH = obj.bool("flipH") ?: false,
            flipV = obj.bool("flipV") ?: false,
            opacityPct = obj.int("opacityPct") ?: 100,
            crop = ImageCropSnapshot(
                left = cropObj?.int("left") ?: 0,
                top = cropObj?.int("top") ?: 0,
                right = cropObj?.int("right") ?: 0,
                bottom = cropObj?.int("bottom") ?: 0,
            ),
            altText = obj.str("altText").orEmpty(),
            decorative = obj.bool("decorative") ?: false,
        )
    }

    fun parseTableSettings(rawJson: String): TableSettingsSnapshot {
        val empty = TableSettingsSnapshot(
            hasSelection = false,
            tableId = null,
            rowId = null,
            cellId = null,
            colIndex = 0,
            colCount = 0,
            styleId = null,
            autoFit = true,
            rowHeightTwips = null,
            colWidthTwips = null,
            repeatHeaderRow = false,
            cellVAlign = "top",
            cellFillHex = "clear",
            tableStyles = emptyList(),
        )
        val obj = parseObject(rawJson) ?: return empty
        val hasSelection = obj.bool("hasSelection") ?: false
        if (!hasSelection) return empty
        val tableStyles = obj.arr("tableStyles").mapNotNull { item ->
            val ts = item.asObj() ?: return@mapNotNull null
            val styleId = ts.str("styleId") ?: ts.str("style_id") ?: return@mapNotNull null
            TableStyleOption(
                styleId = styleId,
                name = ts.str("name")?.takeIf { it.isNotBlank() } ?: styleId,
            )
        }
        return TableSettingsSnapshot(
            hasSelection = true,
            tableId = obj.long("tableId"),
            rowId = obj.long("rowId"),
            cellId = obj.long("cellId"),
            colIndex = obj.int("colIndex") ?: 0,
            colCount = (obj.int("colCount") ?: 1).coerceAtLeast(1),
            styleId = obj.str("styleId"),
            autoFit = obj.bool("autoFit") ?: true,
            rowHeightTwips = obj.int("rowHeightTwips"),
            colWidthTwips = obj.int("colWidthTwips"),
            repeatHeaderRow = obj.bool("repeatHeaderRow") ?: false,
            cellVAlign = obj.str("cellVAlign") ?: "top",
            cellFillHex = obj.str("cellFillHex") ?: "clear",
            tableStyles = tableStyles,
        )
    }
}

/**
 * Host container for the 8 interactive side panes, providing pane switching, manual refresh,
 * close action, and snapshot parsing.
 */
@Composable
fun SidePaneHost(
    activePane: SidePaneKind,
    snapshotJson: String,
    isBusy: Boolean,
    onSelectPane: (SidePaneKind) -> Unit,
    onRefreshPane: () -> Unit,
    onClosePane: () -> Unit,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    onJumpToHeading: (NavigationHeadingItem) -> Unit,
    modifier: Modifier = Modifier,
) {
    var showPanePicker by remember { mutableStateOf(false) }

    Surface(
        modifier = modifier,
        color = MaterialTheme.colorScheme.surface,
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(modifier = Modifier.weight(1f)) {
                    TextButton(
                        onClick = { showPanePicker = true },
                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
                        modifier = Modifier.heightIn(min = 34.dp),
                    ) {
                        Icon(
                            imageVector = iconForSidePane(activePane),
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        AscenderSafeText(
                            text = activePane.title,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Spacer(modifier = Modifier.width(4.dp))
                        Icon(
                            imageVector = Icons.Outlined.ExpandMore,
                            contentDescription = "Switch side pane",
                            modifier = Modifier.size(16.dp),
                        )
                    }
                    DropdownMenu(
                        expanded = showPanePicker,
                        onDismissRequest = { showPanePicker = false },
                    ) {
                        SidePaneKind.entries.forEach { kind ->
                            DropdownMenuItem(
                                leadingIcon = {
                                    Icon(
                                        imageVector = iconForSidePane(kind),
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                },
                                text = {
                                    AscenderSafeText(
                                        text = kind.title,
                                        fontSize = 13.sp,
                                        fontWeight = if (kind == activePane) FontWeight.SemiBold else FontWeight.Normal,
                                    )
                                },
                                onClick = {
                                    showPanePicker = false
                                    onSelectPane(kind)
                                },
                            )
                        }
                    }
                }

                IconButton(
                    onClick = onRefreshPane,
                    enabled = !isBusy,
                    modifier = Modifier.size(34.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = "Refresh pane",
                        modifier = Modifier.size(18.dp),
                    )
                }
                IconButton(
                    onClick = onClosePane,
                    modifier = Modifier.size(34.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = "Close pane",
                        modifier = Modifier.size(18.dp),
                    )
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth(),
            ) {
                when (activePane) {
                    SidePaneKind.NAVIGATION -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseNavigation(snapshotJson)
                        }
                        NavigationPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onJumpToHeading = onJumpToHeading,
                        )
                    }
                    SidePaneKind.STYLES -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseStyles(snapshotJson)
                        }
                        StylesPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                    SidePaneKind.STYLE_INSPECTOR -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseStyleInspector(snapshotJson)
                        }
                        StyleInspectorPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                    SidePaneKind.COMMENTS -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseComments(snapshotJson)
                        }
                        CommentsPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                    SidePaneKind.REVIEWING -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseReviewing(snapshotJson)
                        }
                        ReviewingPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                    SidePaneKind.VERSION_HISTORY -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseVersionHistory(snapshotJson)
                        }
                        VersionHistoryPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                    SidePaneKind.IMAGE_SETTINGS -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseImageSettings(snapshotJson)
                        }
                        ImageSettingsPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                    SidePaneKind.TABLE_SETTINGS -> {
                        val snapshot = remember(snapshotJson) {
                            SidePaneSnapshotParser.parseTableSettings(snapshotJson)
                        }
                        TableSettingsPane(
                            snapshot = snapshot,
                            isBusy = isBusy,
                            onExecuteCommand = onExecuteCommand,
                        )
                    }
                }
            }
        }
    }
}
