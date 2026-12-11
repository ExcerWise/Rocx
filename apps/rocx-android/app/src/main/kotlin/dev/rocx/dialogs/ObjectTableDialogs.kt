package dev.rocx.dialogs

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import kotlin.math.roundToInt
import kotlin.math.roundToLong

private const val EMU_PER_POINT = 12_700.0

/**
 * Renders any Objects & Tables category [ActiveTabletDialog].
 */
@Composable
fun ObjectTableDialogContent(
    dialog: ActiveTabletDialog,
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    when (dialog) {
        is ActiveTabletDialog.InsertTable -> InsertTableDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.TableProperties -> TablePropertiesDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.TableFormula -> TableFormulaDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.TableSort -> TableSortDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.SplitCell -> SplitCellDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.ConvertTextTable -> ConvertTextTableDialog(
            initialTableToText = dialog.tableToText,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.ImageProperties -> ImagePropertiesDialog(
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.ImageCrop -> ImageCropDialog(state, dispatchCommand, onDismiss)
        is ActiveTabletDialog.ImageResize -> ImageResizeDialog(state, dispatchCommand, onDismiss)
        is ActiveTabletDialog.Hyperlink -> HyperlinkDialog(state, dispatchCommand, onDismiss)
        is ActiveTabletDialog.Bookmark -> BookmarkDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.Equation -> EquationDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.InsertSymbol -> InsertSymbolDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.Watermark -> WatermarkDialog(state, dispatchCommand, onDismiss)
        else -> Unit
    }
}

@Composable
private fun InsertTableDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var rowsText by remember { mutableStateOf("3") }
    var colsText by remember { mutableStateOf("3") }
    var styleId by remember { mutableStateOf("TableGrid") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Insert Table",
        subtitle = "Specify grid dimensions and table style",
        onDismiss = onDismiss,
        confirmLabel = "Insert",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            val rows = rowsText.toIntOrNull()?.coerceIn(1, 63)
            val cols = colsText.toIntOrNull()?.coerceIn(1, 63)
            if (rows == null || cols == null) {
                isError = true
                status = "Enter valid row and column counts (1–63)."
                return@TabletDialogFrame
            }
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "rows" to rows,
                    "cols" to cols,
                    "styleId" to styleId.trim().ifEmpty { null },
                )
                dispatchCommand("table.insert", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = rowsText,
                onValueChange = { rowsText = it },
                label = { Text("Rows (1–63)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = colsText,
                onValueChange = { colsText = it },
                label = { Text("Columns (1–63)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        OutlinedTextField(
            value = styleId,
            onValueChange = { styleId = it },
            label = { Text("Table Style ID (optional)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun TablePropertiesDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var alignment by remember { mutableStateOf("left") }
    var widthPt by remember { mutableStateOf("468") }
    var headerRows by remember { mutableStateOf("1") }
    var styleId by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Table Properties",
        subtitle = "Table alignment, width, style, and repeating header rows",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val widthTwips = widthPt.toDoubleOrNull()?.takeIf { it > 0.0 }?.let { (it * 20.0).roundToInt() }
                val payload = JsonPayloadBuilder.obj(
                    "alignment" to alignment,
                    "widthTwips" to widthTwips,
                    "headerRowCount" to (headerRows.toIntOrNull() ?: 0).coerceAtLeast(0),
                    "styleId" to styleId.trim().ifEmpty { null },
                )
                dispatchCommand("table.properties", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel("Table Alignment")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("left" to "Left", "center" to "Center", "right" to "Right").forEach { (id, lbl) ->
                DialogChipButton(lbl, alignment == id, { alignment = id })
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = widthPt,
                onValueChange = { widthPt = it },
                label = { Text("Preferred Width (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = headerRows,
                onValueChange = { headerRows = it },
                label = { Text("Header Rows", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        OutlinedTextField(
            value = styleId,
            onValueChange = { styleId = it },
            label = { Text("Style ID (leave empty to keep current)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TableFormulaDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var formula by remember { mutableStateOf("=SUM(ABOVE)") }
    var numberFormat by remember { mutableStateOf("#,##0.00") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Table Formula",
        subtitle = "Insert a dynamic calculation field in the selected table cell",
        onDismiss = onDismiss,
        confirmLabel = "Insert Formula",
        confirmEnabled = formula.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "formula" to formula.trim(),
                    "numberFormat" to numberFormat.trim().ifEmpty { null },
                )
                dispatchCommand("table.formula", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = formula,
            onValueChange = { formula = it },
            label = { Text("Formula", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("=SUM(ABOVE)", "=SUM(LEFT)", "=AVERAGE(ABOVE)", "=COUNT(ABOVE)", "=MAX(ABOVE)", "=MIN(ABOVE)")
                .forEach { preset ->
                    DialogChipButton(preset, formula == preset, { formula = preset })
                }
        }
        OutlinedTextField(
            value = numberFormat,
            onValueChange = { numberFormat = it },
            label = { Text("Number Format (optional)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun TableSortDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var colIndexText by remember { mutableStateOf("1") }
    var sortType by remember { mutableStateOf("text") }
    var direction by remember { mutableStateOf("ascending") }
    var hasHeaderRow by remember { mutableStateOf(true) }
    var caseSensitive by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Sort Table",
        subtitle = "Sort rows by column value",
        onDismiss = onDismiss,
        confirmLabel = "Sort",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            val colZeroBased = ((colIndexText.toIntOrNull() ?: 1) - 1).coerceAtLeast(0)
            scope.launch {
                val keyObj = JsonPayloadBuilder.obj(
                    "columnIndex" to colZeroBased,
                    "sortType" to sortType,
                    "direction" to direction,
                )
                val payload = """{"keys":[$keyObj],"hasHeaderRow":$hasHeaderRow,"caseSensitive":$caseSensitive}"""
                dispatchCommand("table.sort", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = colIndexText,
            onValueChange = { colIndexText = it },
            label = { Text("Sort by Column (1-based)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        DialogSectionLabel("Type")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("text" to "Text", "number" to "Number", "date" to "Date").forEach { (id, lbl) ->
                DialogChipButton(lbl, sortType == id, { sortType = id })
            }
        }
        DialogSectionLabel("Direction")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("Ascending", direction == "ascending", { direction = "ascending" })
            DialogChipButton("Descending", direction == "descending", { direction = "descending" })
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = hasHeaderRow, onCheckedChange = { hasHeaderRow = it })
            DialogRowLabel("My list has a header row")
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = caseSensitive, onCheckedChange = { caseSensitive = it })
            DialogRowLabel("Case sensitive")
        }
    }
}

@Composable
private fun SplitCellDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var rowsText by remember { mutableStateOf("1") }
    var colsText by remember { mutableStateOf("2") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Split Cells",
        subtitle = "Divide the active table cell into smaller cells",
        onDismiss = onDismiss,
        confirmLabel = "Split",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            val rows = rowsText.toIntOrNull()?.coerceIn(1, 32)
            val cols = colsText.toIntOrNull()?.coerceIn(1, 32)
            if (rows == null || cols == null) {
                isError = true
                status = "Enter valid counts (1–32)."
                return@TabletDialogFrame
            }
            scope.launch {
                val payload = JsonPayloadBuilder.obj("rows" to rows, "cols" to cols)
                dispatchCommand("table.splitCell", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = colsText,
                onValueChange = { colsText = it },
                label = { Text("Number of Columns", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = rowsText,
                onValueChange = { rowsText = it },
                label = { Text("Number of Rows", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConvertTextTableDialog(
    initialTableToText: Boolean,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var tableToText by remember { mutableStateOf(initialTableToText) }
    var separator by remember { mutableStateOf("tab") }
    var customChar by remember { mutableStateOf(";") }
    var columnCountText by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = if (tableToText) "Convert Table to Text" else "Convert Text to Table",
        subtitle = "Transform between delimited paragraphs and a structured table",
        onDismiss = onDismiss,
        confirmLabel = "Convert",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val cmdId = if (tableToText) "table.convertTableToText" else "table.convertTextToTable"
                val payload = JsonPayloadBuilder.obj(
                    "separator" to separator,
                    "customChar" to if (separator == "other") customChar.take(1) else null,
                    "columnCount" to if (!tableToText) columnCountText.toIntOrNull()?.takeIf { it > 0 } else null,
                )
                dispatchCommand(cmdId, payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("Text -> Table", !tableToText, { tableToText = false })
            DialogChipButton("Table -> Text", tableToText, { tableToText = true })
        }

        DialogSectionLabel("Separate text at")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                "tab" to "Tabs",
                "comma" to "Commas",
                "paragraph" to "Paragraph Marks",
                "other" to "Other",
            ).forEach { (id, lbl) ->
                DialogChipButton(lbl, separator == id, { separator = id })
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (separator == "other") {
                OutlinedTextField(
                    value = customChar,
                    onValueChange = { customChar = it },
                    label = { Text("Delimiter Character", lineHeight = 18.sp) },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
            }
            if (!tableToText) {
                OutlinedTextField(
                    value = columnCountText,
                    onValueChange = { columnCountText = it },
                    label = { Text("Columns (auto if blank)", lineHeight = 18.sp) },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ImagePropertiesDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var altText by remember { mutableStateOf("") }
    var title by remember { mutableStateOf("") }
    var decorative by remember { mutableStateOf(false) }
    var wrapMode by remember { mutableStateOf("inline") }
    var opacityPct by remember { mutableFloatStateOf(100f) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Image Properties",
        subtitle = "Insert via Photo Picker or edit alt text, wrapping, and opacity",
        onDismiss = onDismiss,
        confirmLabel = "Apply Properties",
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            OutlinedButton(
                onClick = {
                    callbacks.onLaunchPhotoPicker()
                    onDismiss()
                },
                modifier = Modifier.heightIn(min = 42.dp),
            ) {
                Text("Pick Image...", fontSize = 13.sp, lineHeight = 20.sp)
            }
        },
        onConfirm = {
            scope.launch {
                val did = state.selectedDrawingId
                val metaPayload = JsonPayloadBuilder.obj(
                    "drawingId" to did,
                    "altText" to altText,
                    "title" to title.ifBlank { null },
                    "decorative" to decorative,
                )
                val wrapPayload = JsonPayloadBuilder.obj(
                    "drawingId" to did,
                    "mode" to wrapMode,
                )
                val opacityPayload = JsonPayloadBuilder.obj(
                    "drawingId" to did,
                    "opacityPct" to opacityPct.roundToInt().coerceIn(0, 100),
                )
                for ((cmd, json) in listOf(
                    "image.metadata" to metaPayload,
                    "image.wrap" to wrapPayload,
                    "image.opacity" to opacityPayload,
                )) {
                    val res = dispatchCommand(cmd, json)
                    if (res.isFailure) {
                        isError = true
                        status = res.exceptionOrNull()?.message
                        return@launch
                    }
                }
                onDismiss()
            }
        },
    ) {
        OutlinedTextField(
            value = title,
            onValueChange = { title = it },
            label = { Text("Image Title", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = altText,
            onValueChange = { altText = it },
            label = { Text("Alt Text (for screen readers)", lineHeight = 18.sp) },
            minLines = 2,
            modifier = Modifier.fillMaxWidth(),
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = decorative, onCheckedChange = { decorative = it })
            DialogRowLabel("Mark as decorative (ignore in accessibility tree)")
        }

        DialogSectionLabel("Text Wrapping")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                "inline" to "In Line",
                "square" to "Square",
                "tight" to "Tight",
                "through" to "Through",
                "topAndBottom" to "Top & Bottom",
                "behindText" to "Behind Text",
                "inFrontOfText" to "In Front",
            ).forEach { (id, lbl) ->
                DialogChipButton(lbl, wrapMode == id, { wrapMode = id })
            }
        }

        DialogSectionLabel("Opacity: ${opacityPct.roundToInt()}%")
        Slider(
            value = opacityPct,
            onValueChange = { opacityPct = it },
            valueRange = 0f..100f,
        )
    }
}

@Composable
private fun ImageCropDialog(
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var leftPct by remember { mutableStateOf("0") }
    var topPct by remember { mutableStateOf("0") }
    var rightPct by remember { mutableStateOf("0") }
    var bottomPct by remember { mutableStateOf("0") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Crop Image",
        subtitle = "Enter edge crop percentages (0% – 90%)",
        onDismiss = onDismiss,
        confirmLabel = "Apply Crop",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            fun pctToFixed(raw: String): Int =
                ((raw.toDoubleOrNull() ?: 0.0).coerceIn(0.0, 90.0) * 1000.0).roundToInt()

            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "drawingId" to state.selectedDrawingId,
                    "left" to pctToFixed(leftPct),
                    "top" to pctToFixed(topPct),
                    "right" to pctToFixed(rightPct),
                    "bottom" to pctToFixed(bottomPct),
                )
                dispatchCommand("image.crop", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            OutlinedTextField(
                value = leftPct,
                onValueChange = { leftPct = it },
                label = { Text("Left %", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = topPct,
                onValueChange = { topPct = it },
                label = { Text("Top %", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = rightPct,
                onValueChange = { rightPct = it },
                label = { Text("Right %", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = bottomPct,
                onValueChange = { bottomPct = it },
                label = { Text("Bottom %", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
private fun ImageResizeDialog(
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var widthPt by remember { mutableStateOf("216") }
    var heightPt by remember { mutableStateOf("144") }
    var lockAspect by remember { mutableStateOf(true) }
    var aspectRatio by remember { mutableStateOf(216.0 / 144.0) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Resize Image",
        subtitle = "Set exact dimensions in points (72 pt = 1 inch)",
        onDismiss = onDismiss,
        confirmLabel = "Resize",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            val w = widthPt.toDoubleOrNull()?.takeIf { it > 0.0 }
            val h = heightPt.toDoubleOrNull()?.takeIf { it > 0.0 }
            if (w == null || h == null) {
                isError = true
                status = "Enter positive width and height in points."
                return@TabletDialogFrame
            }
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "drawingId" to state.selectedDrawingId,
                    "widthEmu" to (w * EMU_PER_POINT).roundToLong(),
                    "heightEmu" to (h * EMU_PER_POINT).roundToLong(),
                )
                dispatchCommand("image.resize", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = widthPt,
                onValueChange = { next ->
                    widthPt = next
                    if (lockAspect) {
                        next.toDoubleOrNull()?.takeIf { it > 0.0 }?.let { w ->
                            heightPt = ((w / aspectRatio) * 10.0).roundToInt().div(10.0).toString()
                        }
                    }
                },
                label = { Text("Width (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = heightPt,
                onValueChange = { next ->
                    heightPt = next
                    if (lockAspect) {
                        next.toDoubleOrNull()?.takeIf { it > 0.0 }?.let { h ->
                            widthPt = ((h * aspectRatio) * 10.0).roundToInt().div(10.0).toString()
                        }
                    }
                },
                label = { Text("Height (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(
                checked = lockAspect,
                onCheckedChange = { checked ->
                    lockAspect = checked
                    val w = widthPt.toDoubleOrNull()
                    val h = heightPt.toDoubleOrNull()
                    if (checked && w != null && h != null && h > 0.0) {
                        aspectRatio = w / h
                    }
                },
            )
            DialogRowLabel("Lock aspect ratio")
        }
    }
}

@Composable
private fun HyperlinkDialog(
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var text by remember { mutableStateOf(state.activeSelectionText) }
    var url by remember { mutableStateOf("https://") }
    var anchor by remember { mutableStateOf("") }
    var tooltip by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Insert Hyperlink",
        subtitle = "Link selected text to a web address or document bookmark",
        onDismiss = onDismiss,
        confirmLabel = "Insert Link",
        confirmEnabled = url.isNotBlank() || anchor.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "url" to url.trim().ifEmpty { null },
                    "anchor" to anchor.trim().ifEmpty { null },
                    "text" to text.trim().ifEmpty { null },
                    "tooltip" to tooltip.trim().ifEmpty { null },
                )
                dispatchCommand("insert.hyperlink", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = text,
            onValueChange = { text = it },
            label = { Text("Display Text (optional)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = url,
            onValueChange = { url = it },
            label = { Text("Web URL (https://...)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = anchor,
            onValueChange = { anchor = it },
            label = { Text("Bookmark Anchor (optional)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = tooltip,
            onValueChange = { tooltip = it },
            label = { Text("ScreenTip (optional)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun BookmarkDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Bookmark",
        subtitle = "Insert a named bookmark at the active cursor or selection",
        onDismiss = onDismiss,
        confirmLabel = "Add Bookmark",
        confirmEnabled = name.trim().isNotEmpty(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj("name" to name.trim())
                dispatchCommand("insert.bookmark", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = name,
            onValueChange = { name = it },
            label = { Text("Bookmark Name", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EquationDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var latex by remember { mutableStateOf("""\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}""") }
    var displayMode by remember { mutableStateOf(true) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Insert Equation",
        subtitle = "Enter LaTeX math notation rendered to native OMML",
        onDismiss = onDismiss,
        confirmLabel = "Insert Equation",
        confirmEnabled = latex.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "latex" to latex.trim(),
                    "display" to displayMode,
                )
                dispatchCommand("insert.equation", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = latex,
            onValueChange = { latex = it },
            label = { Text("LaTeX Expression", lineHeight = 18.sp) },
            minLines = 2,
            modifier = Modifier.fillMaxWidth(),
        )
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                """\frac{a}{b}""",
                """\sqrt{x}""",
                """\sum_{i=1}^{n} x_i""",
                """\int_{0}^{1} f(x)\,dx""",
                """x^{2} + y^{2} = r^{2}""",
            ).forEach { snippet ->
                DialogChipButton(
                    label = snippet,
                    selected = false,
                    onClick = { latex = if (latex.isBlank()) snippet else "$latex $snippet" },
                )
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = displayMode, onCheckedChange = { displayMode = it })
            DialogRowLabel("Display mode (centered equation block)")
        }
    }
}

private data class SymbolEntry(val symbol: String, val name: String)

private val CURATED_SYMBOLS = listOf(
    SymbolEntry("©", "Copyright"),
    SymbolEntry("®", "Registered"),
    SymbolEntry("™", "Trademark"),
    SymbolEntry("§", "Section"),
    SymbolEntry("¶", "Pilcrow"),
    SymbolEntry("†", "Dagger"),
    SymbolEntry("‡", "Double Dagger"),
    SymbolEntry("•", "Bullet"),
    SymbolEntry("…", "Ellipsis"),
    SymbolEntry("—", "Em Dash"),
    SymbolEntry("–", "En Dash"),
    SymbolEntry("±", "Plus-Minus"),
    SymbolEntry("×", "Multiply"),
    SymbolEntry("÷", "Divide"),
    SymbolEntry("≤", "Less or Equal"),
    SymbolEntry("≥", "Greater or Equal"),
    SymbolEntry("≠", "Not Equal"),
    SymbolEntry("≈", "Approximately"),
    SymbolEntry("∞", "Infinity"),
    SymbolEntry("€", "Euro"),
    SymbolEntry("£", "Pound"),
    SymbolEntry("¥", "Yen"),
    SymbolEntry("°", "Degree"),
    SymbolEntry("α", "Alpha"),
    SymbolEntry("β", "Beta"),
    SymbolEntry("γ", "Gamma"),
    SymbolEntry("Δ", "Delta"),
    SymbolEntry("π", "Pi"),
    SymbolEntry("Σ", "Sigma"),
    SymbolEntry("Ω", "Omega"),
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InsertSymbolDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var selectedSymbol by remember { mutableStateOf("©") }
    var customCodePoint by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Insert Symbol",
        subtitle = "Pick a common symbol or enter a Unicode hex code point",
        onDismiss = onDismiss,
        confirmLabel = "Insert",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val cp = customCodePoint.trim().removePrefix("U+").removePrefix("u+")
                val payload = if (cp.isNotEmpty()) {
                    val code = cp.toIntOrNull(16)
                    if (code == null || code <= 0) {
                        isError = true
                        status = "Invalid Unicode hex code point."
                        return@launch
                    }
                    JsonPayloadBuilder.obj("codePoint" to code)
                } else {
                    JsonPayloadBuilder.obj("symbol" to selectedSymbol)
                }
                dispatchCommand("insert.symbol", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        StationaryBorderedLazyList(
            height = 200.dp,
            isEmpty = false,
        ) {
            items(CURATED_SYMBOLS, key = { it.symbol }) { entry ->
                val isSelected = entry.symbol == selectedSymbol && customCodePoint.isBlank()
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable {
                            selectedSymbol = entry.symbol
                            customCodePoint = ""
                        }
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = entry.symbol,
                        fontSize = 20.sp,
                        lineHeight = 28.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.width(40.dp),
                    )
                    DialogRowLabel(entry.name)
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
        OutlinedTextField(
            value = customCodePoint,
            onValueChange = { customCodePoint = it },
            label = { Text("Custom Unicode Hex (e.g. U+2192)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun WatermarkDialog(
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var kind by remember { mutableStateOf("text") }
    var text by remember { mutableStateOf("CONFIDENTIAL") }
    var colorHex by remember { mutableStateOf("C0C0C0") }
    var diagonal by remember { mutableStateOf(true) }
    var semitransparent by remember { mutableStateOf(true) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Watermark",
        subtitle = "Add or remove a background text watermark on section pages",
        onDismiss = onDismiss,
        confirmLabel = if (kind == "none") "Remove Watermark" else "Apply Watermark",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = if (kind == "none") {
                    JsonPayloadBuilder.obj("kind" to "none")
                } else {
                    JsonPayloadBuilder.obj(
                        "kind" to "text",
                        "text" to text.trim().ifEmpty { "DRAFT" },
                        "fontFamily" to state.availableFonts.firstOrNull(),
                        "colorHex" to colorHex.trim().removePrefix("#").ifEmpty { "C0C0C0" },
                        "diagonal" to diagonal,
                        "semitransparent" to semitransparent,
                    )
                }
                dispatchCommand("insert.watermark", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("Text Watermark", kind == "text", { kind = "text" })
            DialogChipButton("No Watermark", kind == "none", { kind = "none" })
        }
        if (kind == "text") {
            OutlinedTextField(
                value = text,
                onValueChange = { text = it },
                label = { Text("Watermark Text", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                listOf("CONFIDENTIAL", "DRAFT", "DO NOT COPY", "SAMPLE").forEach { preset ->
                    DialogChipButton(preset, text == preset, { text = preset })
                }
            }
            OutlinedTextField(
                value = colorHex,
                onValueChange = { colorHex = it },
                label = { Text("Color (Hex)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = diagonal, onCheckedChange = { diagonal = it })
                DialogRowLabel("Diagonal layout")
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = semitransparent, onCheckedChange = { semitransparent = it })
                DialogRowLabel("Semitransparent")
            }
        }
    }
}
