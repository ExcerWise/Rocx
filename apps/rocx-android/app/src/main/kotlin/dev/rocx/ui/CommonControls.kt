package dev.rocx.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Comment
import androidx.compose.material.icons.automirrored.outlined.FormatAlignLeft
import androidx.compose.material.icons.automirrored.outlined.FormatAlignRight
import androidx.compose.material.icons.automirrored.outlined.FormatIndentDecrease
import androidx.compose.material.icons.automirrored.outlined.FormatIndentIncrease
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
import androidx.compose.material.icons.automirrored.outlined.MenuOpen
import androidx.compose.material.icons.automirrored.outlined.NoteAdd
import androidx.compose.material.icons.automirrored.outlined.Notes
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.automirrored.outlined.Redo
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.outlined.Bookmark
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.ContentCut
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.FileDownload
import androidx.compose.material.icons.outlined.FindInPage
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.FormatAlignCenter
import androidx.compose.material.icons.outlined.FormatAlignJustify
import androidx.compose.material.icons.outlined.FormatBold
import androidx.compose.material.icons.outlined.FormatClear
import androidx.compose.material.icons.outlined.FormatColorFill
import androidx.compose.material.icons.outlined.FormatColorText
import androidx.compose.material.icons.outlined.FormatItalic
import androidx.compose.material.icons.outlined.FormatUnderlined
import androidx.compose.material.icons.outlined.Functions
import androidx.compose.material.icons.outlined.History
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.Palette
import androidx.compose.material.icons.outlined.Print
import androidx.compose.material.icons.outlined.RateReview
import androidx.compose.material.icons.outlined.Save
import androidx.compose.material.icons.outlined.SaveAs
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.StrikethroughS
import androidx.compose.material.icons.outlined.Style
import androidx.compose.material.icons.outlined.Subscript
import androidx.compose.material.icons.outlined.Superscript
import androidx.compose.material.icons.outlined.SwapHoriz
import androidx.compose.material.icons.outlined.TableChart
import androidx.compose.material.icons.outlined.TrackChanges
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material.icons.outlined.ViewSidebar
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp
import uniffi.rocx_android.AndroidChromeSlot
import kotlin.math.ceil

/**
 * Pure layout constants and helpers shared across tablet chrome and side panes.
 */
object CommonControlsDefaults {
    const val SCROLLBAR_WIDTH_DP: Int = 10
    const val MIN_LINE_HEIGHT_MULTIPLIER: Float = 1.35f

    /**
     * Enforces a line height of at least [MIN_LINE_HEIGHT_MULTIPLIER] * [fontSizeSp] so
     * typography ascenders and descenders are never clipped.
     */
    fun computeSafeLineHeightSp(
        fontSizeSp: Float,
        requestedLineHeightSp: Float? = null,
    ): Float {
        val safeFont = fontSizeSp.coerceAtLeast(10f)
        val minRequired = ceil(safeFont * MIN_LINE_HEIGHT_MULTIPLIER)
        val requested = requestedLineHeightSp?.takeIf { it.isFinite() && it > 0f } ?: 0f
        return maxOf(requested, minRequired)
    }
}

/**
 * Text label that guarantees `lineHeight >= fontSize * 1.35f` and sufficient vertical room
 * for ascenders and descenders.
 */
@Composable
fun AscenderSafeText(
    text: String,
    modifier: Modifier = Modifier,
    color: Color = Color.Unspecified,
    fontSize: TextUnit = TextUnit.Unspecified,
    fontWeight: FontWeight? = null,
    lineHeight: TextUnit = TextUnit.Unspecified,
    textAlign: TextAlign? = null,
    overflow: TextOverflow = TextOverflow.Ellipsis,
    maxLines: Int = Int.MAX_VALUE,
    style: TextStyle = MaterialTheme.typography.bodyMedium,
) {
    val resolvedFontSizeSp = when {
        fontSize.isSpecified && fontSize.isSp -> fontSize.value
        style.fontSize.isSpecified && style.fontSize.isSp -> style.fontSize.value
        else -> 14f
    }
    val requestedLineHeightSp = when {
        lineHeight.isSpecified && lineHeight.isSp -> lineHeight.value
        style.lineHeight.isSpecified && style.lineHeight.isSp -> style.lineHeight.value
        else -> null
    }
    val safeLineHeight = CommonControlsDefaults.computeSafeLineHeightSp(
        fontSizeSp = resolvedFontSizeSp,
        requestedLineHeightSp = requestedLineHeightSp,
    ).sp
    val minHeightDp = (safeLineHeight.value * 1.15f).dp

    Text(
        text = text,
        modifier = modifier.heightIn(min = minHeightDp),
        color = color,
        fontSize = fontSize,
        fontWeight = fontWeight,
        lineHeight = safeLineHeight,
        textAlign = textAlign,
        overflow = overflow,
        maxLines = maxLines,
        style = style.copy(lineHeight = safeLineHeight),
    )
}

/**
 * Non-overlapping vertical scrollbar track for a [LazyListState], reserving explicit layout width.
 */
@Composable
fun VerticalScrollTrack(
    listState: LazyListState,
    modifier: Modifier = Modifier,
    trackWidth: Dp = CommonControlsDefaults.SCROLLBAR_WIDTH_DP.dp,
    trackColor: Color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
    thumbColor: Color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f),
    alwaysReserveSpace: Boolean = true,
) {
    val isScrollable by remember {
        derivedStateOf {
            listState.canScrollForward || listState.canScrollBackward
        }
    }
    if (!isScrollable && !alwaysReserveSpace) {
        return
    }

    val thumbFraction by remember {
        derivedStateOf {
            val info = listState.layoutInfo
            val total = info.totalItemsCount.coerceAtLeast(1)
            val visible = info.visibleItemsInfo.size.coerceAtLeast(1)
            (visible.toFloat() / total.toFloat()).coerceIn(0.12f, 1f)
        }
    }
    val scrollProgress by remember {
        derivedStateOf {
            val info = listState.layoutInfo
            val total = info.totalItemsCount
            val visible = info.visibleItemsInfo.size
            val maxFirst = (total - visible).coerceAtLeast(1)
            (listState.firstVisibleItemIndex.toFloat() / maxFirst.toFloat()).coerceIn(0f, 1f)
        }
    }

    Canvas(
        modifier = modifier
            .width(trackWidth)
            .fillMaxHeight()
            .background(if (isScrollable) trackColor else Color.Transparent),
    ) {
        if (!isScrollable) return@Canvas
        val thumbH = (size.height * thumbFraction).coerceAtLeast(24f)
        val travel = (size.height - thumbH).coerceAtLeast(0f)
        val top = travel * scrollProgress
        val inset = 2.dp.toPx()
        drawRoundRect(
            color = thumbColor,
            topLeft = Offset(inset, top + inset),
            size = Size(
                width = (size.width - inset * 2f).coerceAtLeast(2f),
                height = (thumbH - inset * 2f).coerceAtLeast(8f),
            ),
            cornerRadius = CornerRadius(5f, 5f),
        )
    }
}

/**
 * Non-overlapping vertical scrollbar track for a [ScrollState], reserving explicit layout width.
 */
@Composable
fun VerticalScrollTrack(
    scrollState: ScrollState,
    modifier: Modifier = Modifier,
    trackWidth: Dp = CommonControlsDefaults.SCROLLBAR_WIDTH_DP.dp,
    trackColor: Color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
    thumbColor: Color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f),
    alwaysReserveSpace: Boolean = true,
) {
    val isScrollable by remember {
        derivedStateOf {
            scrollState.maxValue > 0 && scrollState.maxValue < Int.MAX_VALUE
        }
    }
    if (!isScrollable && !alwaysReserveSpace) {
        return
    }

    val thumbFraction by remember {
        derivedStateOf {
            val maxVal = scrollState.maxValue
            val viewport = scrollState.viewportSize.coerceAtLeast(1)
            val total = (maxVal + viewport).coerceAtLeast(1)
            (viewport.toFloat() / total.toFloat()).coerceIn(0.12f, 1f)
        }
    }
    val scrollProgress by remember {
        derivedStateOf {
            val maxVal = scrollState.maxValue.coerceAtLeast(1)
            (scrollState.value.toFloat() / maxVal.toFloat()).coerceIn(0f, 1f)
        }
    }

    Canvas(
        modifier = modifier
            .width(trackWidth)
            .fillMaxHeight()
            .background(if (isScrollable) trackColor else Color.Transparent),
    ) {
        if (!isScrollable) return@Canvas
        val thumbH = (size.height * thumbFraction).coerceAtLeast(24f)
        val travel = (size.height - thumbH).coerceAtLeast(0f)
        val top = travel * scrollProgress
        val inset = 2.dp.toPx()
        drawRoundRect(
            color = thumbColor,
            topLeft = Offset(inset, top + inset),
            size = Size(
                width = (size.width - inset * 2f).coerceAtLeast(2f),
                height = (thumbH - inset * 2f).coerceAtLeast(8f),
            ),
            cornerRadius = CornerRadius(5f, 5f),
        )
    }
}

/**
 * Scroll container for vertical column content that places [VerticalScrollTrack] beside the
 * scrollable viewport so the scrollbar never overlays or hides child controls.
 */
@Composable
fun ScrollbarContainer(
    modifier: Modifier = Modifier,
    scrollState: ScrollState = rememberScrollState(),
    trackWidth: Dp = CommonControlsDefaults.SCROLLBAR_WIDTH_DP.dp,
    alwaysReserveTrack: Boolean = true,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    verticalArrangement: Arrangement.Vertical = Arrangement.Top,
    content: @Composable ColumnScope.() -> Unit,
) {
    Row(modifier = modifier) {
        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxHeight()
                .verticalScroll(scrollState)
                .padding(contentPadding),
            verticalArrangement = verticalArrangement,
            content = content,
        )
        VerticalScrollTrack(
            scrollState = scrollState,
            trackWidth = trackWidth,
            alwaysReserveSpace = alwaysReserveTrack,
        )
    }
}

/**
 * Scroll container for a [LazyColumn] that reserves dedicated layout width for [VerticalScrollTrack]
 * alongside the list so the scrollbar never overlays list items.
 */
@Composable
fun ScrollbarContainer(
    listState: LazyListState,
    modifier: Modifier = Modifier,
    trackWidth: Dp = CommonControlsDefaults.SCROLLBAR_WIDTH_DP.dp,
    alwaysReserveTrack: Boolean = true,
    content: @Composable (Modifier) -> Unit,
) {
    Row(modifier = modifier) {
        content(
            Modifier
                .weight(1f)
                .fillMaxHeight(),
        )
        VerticalScrollTrack(
            listState = listState,
            trackWidth = trackWidth,
            alwaysReserveSpace = alwaysReserveTrack,
        )
    }
}

/**
 * List container with a stationary outer border wrapping an inner [LazyColumn] and a
 * non-overlapping [VerticalScrollTrack]. The outer border never scrolls with the items.
 */
@Composable
fun BorderedScrollList(
    modifier: Modifier = Modifier,
    listState: LazyListState = rememberLazyListState(),
    isEmpty: Boolean = false,
    emptyContent: @Composable () -> Unit = {},
    shape: Shape = RoundedCornerShape(10.dp),
    borderStroke: BorderStroke = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    containerColor: Color = MaterialTheme.colorScheme.surface,
    contentPadding: PaddingValues = PaddingValues(vertical = 4.dp),
    trackWidth: Dp = CommonControlsDefaults.SCROLLBAR_WIDTH_DP.dp,
    alwaysReserveTrack: Boolean = true,
    itemsContent: LazyListScope.() -> Unit,
) {
    Surface(
        modifier = modifier,
        shape = shape,
        color = containerColor,
        border = borderStroke,
    ) {
        if (isEmpty) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(16.dp),
                contentAlignment = Alignment.Center,
            ) {
                emptyContent()
            }
        } else {
            ScrollbarContainer(
                listState = listState,
                modifier = Modifier.fillMaxSize(),
                trackWidth = trackWidth,
                alwaysReserveTrack = alwaysReserveTrack,
            ) { listModifier ->
                LazyColumn(
                    state = listState,
                    modifier = listModifier,
                    contentPadding = contentPadding,
                    content = itemsContent,
                )
            }
        }
    }
}

/**
 * Maps a chrome slot identifier to a Material icon using `Icons.AutoMirrored.Outlined.*`
 * for directional symbols.
 */
fun iconForChromeSlot(slotId: String): ImageVector = when (slotId) {
    "file.new", "file.newFromTemplate" -> Icons.AutoMirrored.Outlined.NoteAdd
    "file.startScreen" -> Icons.Outlined.Description
    "file.open" -> Icons.Outlined.FolderOpen
    "file.save" -> Icons.Outlined.Save
    "file.saveAs" -> Icons.Outlined.SaveAs
    "file.print", "view.printPreview" -> Icons.Outlined.Print
    "file.exportPdf", "file.exportMarkdown", "file.exportOdt" -> Icons.Outlined.FileDownload
    "file.newWindow" -> Icons.AutoMirrored.Outlined.OpenInNew
    "edit.undo" -> Icons.AutoMirrored.Outlined.Undo
    "edit.redo" -> Icons.AutoMirrored.Outlined.Redo
    "edit.cut" -> Icons.Outlined.ContentCut
    "edit.copy" -> Icons.Outlined.ContentCopy
    "edit.paste", "edit.pastePlain" -> Icons.Outlined.ContentPaste
    "edit.find", "edit.replace", "edit.goTo" -> Icons.Outlined.FindInPage
    "text.bold" -> Icons.Outlined.FormatBold
    "text.italic" -> Icons.Outlined.FormatItalic
    "text.underline" -> Icons.Outlined.FormatUnderlined
    "text.strikethrough" -> Icons.Outlined.StrikethroughS
    "text.subscript" -> Icons.Outlined.Subscript
    "text.superscript" -> Icons.Outlined.Superscript
    "text.clearFormatting" -> Icons.Outlined.FormatClear
    "text.color" -> Icons.Outlined.FormatColorText
    "text.highlight" -> Icons.Outlined.FormatColorFill
    "paragraph.alignLeft" -> Icons.AutoMirrored.Outlined.FormatAlignLeft
    "paragraph.alignCenter" -> Icons.Outlined.FormatAlignCenter
    "paragraph.alignRight" -> Icons.AutoMirrored.Outlined.FormatAlignRight
    "paragraph.alignJustify" -> Icons.Outlined.FormatAlignJustify
    "paragraph.listBullet" -> Icons.AutoMirrored.Outlined.FormatListBulleted
    "paragraph.increaseIndent" -> Icons.AutoMirrored.Outlined.FormatIndentIncrease
    "paragraph.decreaseIndent" -> Icons.AutoMirrored.Outlined.FormatIndentDecrease
    "insert.table", "table.insert" -> Icons.Outlined.TableChart
    "insert.image" -> Icons.Outlined.Image
    "insert.hyperlink" -> Icons.Outlined.Link
    "insert.bookmark" -> Icons.Outlined.Bookmark
    "insert.equation", "equation.edit" -> Icons.Outlined.Functions
    "comment.new" -> Icons.AutoMirrored.Outlined.Comment
    "review.track_changes", "review.reviewingPane" -> Icons.Outlined.TrackChanges
    "view.navigationPane" -> Icons.AutoMirrored.Outlined.Notes
    "view.paragraphMarks" -> Icons.AutoMirrored.Outlined.Notes
    "view.ribbonCollapsed" -> Icons.Outlined.ExpandLess
    "view.chrome_mode" -> Icons.Outlined.SwapHoriz
    "view.darkCanvas" -> Icons.Outlined.DarkMode
    "view.printLayout", "view.webLayout", "view.draftView", "view.outlineView" -> Icons.Outlined.Visibility
    "styles.inspector", "styles.pane" -> Icons.Outlined.Style
    "version.history" -> Icons.Outlined.History
    "app.settings" -> Icons.Outlined.Settings
    else -> when {
        slotId.startsWith("table.") -> Icons.Outlined.TableChart
        slotId.startsWith("image.") -> Icons.Outlined.Image
        slotId.startsWith("style") -> Icons.Outlined.Palette
        slotId.startsWith("review.") -> Icons.Outlined.RateReview
        slotId.startsWith("comment.") -> Icons.AutoMirrored.Outlined.Comment
        slotId.startsWith("view.") -> Icons.Outlined.ViewSidebar
        else -> Icons.Outlined.Tune
    }
}

/**
 * Compact tactile button representing one [AndroidChromeSlot] across Ribbon, Classic Toolbars,
 * and Quick Access Bar.
 */
@Composable
fun ChromeSlotButton(
    slot: AndroidChromeSlot,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    showLabel: Boolean = true,
    iconOnly: Boolean = false,
) {
    val containerColor = if (slot.checked) {
        MaterialTheme.colorScheme.primaryContainer
    } else {
        Color.Transparent
    }
    val contentColor = when {
        !slot.enabled -> MaterialTheme.colorScheme.onSurface.copy(alpha = 0.38f)
        slot.checked -> MaterialTheme.colorScheme.onPrimaryContainer
        else -> MaterialTheme.colorScheme.onSurface
    }
    val border = if (slot.checked) {
        BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.55f))
    } else {
        null
    }

    Surface(
        modifier = modifier
            .heightIn(min = 36.dp)
            .clickable(enabled = slot.enabled, onClick = onClick),
        shape = RoundedCornerShape(8.dp),
        color = containerColor,
        contentColor = contentColor,
        border = border,
    ) {
        Row(
            modifier = Modifier.padding(
                horizontal = if (iconOnly) 8.dp else 10.dp,
                vertical = 6.dp,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = iconForChromeSlot(slot.id),
                contentDescription = slot.label,
                tint = LocalContentColor.current,
                modifier = Modifier.size(18.dp),
            )
            if (!iconOnly && showLabel) {
                AscenderSafeText(
                    text = slot.label,
                    fontSize = 12.sp,
                    color = LocalContentColor.current,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (!iconOnly && (slot.shape == "dropdown" || slot.shape == "color_split")) {
                Icon(
                    imageVector = Icons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = LocalContentColor.current.copy(alpha = 0.7f),
                    modifier = Modifier.size(14.dp),
                )
            }
            if (!iconOnly && slot.shape == "stepper") {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.MenuOpen,
                    contentDescription = null,
                    tint = LocalContentColor.current.copy(alpha = 0.65f),
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}
