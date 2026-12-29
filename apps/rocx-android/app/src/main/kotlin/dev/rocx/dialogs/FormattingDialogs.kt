package dev.rocx.dialogs

import androidx.compose.ui.res.stringResource
import dev.rocx.R
import kotlin.math.roundToInt
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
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
import org.json.JSONObject
import kotlin.math.roundToInt

/**
 * Renders any Formatting category [ActiveTabletDialog].
 */
@Composable
fun FormattingDialogContent(
    dialog: ActiveTabletDialog,
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onOpenDialog: (ActiveTabletDialog) -> Unit,
    onDismiss: () -> Unit,
) {
    when (dialog) {
        is ActiveTabletDialog.Font -> FontDialog(state, dispatchCommand, onDismiss)
        is ActiveTabletDialog.Paragraph -> ParagraphDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.Tabs -> TabsDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.BordersAndShading -> BordersAndShadingDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.PageSetup -> PageSetupDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.PageBorders -> PageBordersDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.StylesManager -> StylesManagerDialog(
            dispatchCommand = dispatchCommand,
            onOpenNewOrModify = { styleId ->
                onOpenDialog(ActiveTabletDialog.NewOrModifyStyle(modifyStyleId = styleId))
            },
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.NewOrModifyStyle -> NewOrModifyStyleDialog(
            modifyStyleId = dialog.modifyStyleId,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.TableStyle -> TableStyleDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.MultilevelList -> MultilevelListDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.DropCap -> DropCapDialog(state, dispatchCommand, onDismiss)
        is ActiveTabletDialog.LineNumbers -> LineNumbersDialog(dispatchCommand, onDismiss)
        else -> Unit
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FontDialog(
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val fonts = remember(state.availableFonts) {
        state.availableFonts.ifEmpty { listOf("Calibri", "Times New Roman", "Arial", "Courier New") }
    }
    var selectedFamily by remember { mutableStateOf(fonts.first()) }
    var showFontMenu by remember { mutableStateOf(false) }
    var fontSizeText by remember { mutableStateOf("11") }
    var bold by remember { mutableStateOf(false) }
    var italic by remember { mutableStateOf(false) }
    var underlineStyle by remember { mutableStateOf("none") }
    var strike by remember { mutableStateOf(false) }
    var allCaps by remember { mutableStateOf(false) }
    var smallCaps by remember { mutableStateOf(false) }
    var subscript by remember { mutableStateOf(false) }
    var superscript by remember { mutableStateOf(false) }
    var letterSpacingPt by remember { mutableStateOf("0") }
    var colorHex by remember { mutableStateOf("000000") }
    var highlightHex by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }
    var isRunning by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Font",
        subtitle = "Character formatting, typeface, and spacing",
        onDismiss = onDismiss,
        confirmLabel = if (isRunning) "Applying..." else "Apply",
        confirmEnabled = !isRunning,
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                isRunning = true
                isError = false
                val cmds = buildList {
                    add("text.fontFamily" to JsonPayloadBuilder.obj("family" to selectedFamily))
                    fontSizeText.toDoubleOrNull()?.takeIf { it in 1.0..1638.0 }?.let { sz ->
                        add("text.fontSize" to JsonPayloadBuilder.obj("sizePt" to sz))
                    }
                    add("text.bold" to JsonPayloadBuilder.obj("value" to bold))
                    add("text.italic" to JsonPayloadBuilder.obj("value" to italic))
                    add("text.underline" to JsonPayloadBuilder.obj("value" to underlineStyle))
                    add("text.strike" to JsonPayloadBuilder.obj("value" to strike))
                    add("text.caps" to JsonPayloadBuilder.obj("value" to allCaps))
                    add("text.smallCaps" to JsonPayloadBuilder.obj("value" to smallCaps))
                    if (subscript) add("text.subscript" to JsonPayloadBuilder.obj("value" to true))
                    if (superscript) add("text.superscript" to JsonPayloadBuilder.obj("value" to true))
                    letterSpacingPt.toDoubleOrNull()?.let { sp ->
                        add("text.letterSpacing" to JsonPayloadBuilder.obj("pt" to sp))
                    }
                    val trimmedColor = colorHex.trim().removePrefix("#")
                    if (trimmedColor.length == 6) {
                        add("text.color" to JsonPayloadBuilder.obj("color" to trimmedColor))
                    }
                    val trimmedHighlight = highlightHex.trim().removePrefix("#")
                    if (trimmedHighlight.isNotEmpty()) {
                        add("text.highlight" to JsonPayloadBuilder.obj("color" to trimmedHighlight))
                    }
                }
                val failure = dispatchBatch(dispatchCommand, cmds)
                isRunning = false
                if (failure == null) {
                    onDismiss()
                } else {
                    isError = true
                    status = failure
                }
            }
        },
    ) {
        DialogSectionLabel("Font Family & Size")
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(modifier = Modifier.weight(1f)) {
                OutlinedButton(
                    onClick = { showFontMenu = true },
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp),
                ) {
                    Text(selectedFamily, fontSize = 14.sp, lineHeight = 22.sp)
                }
                DropdownMenu(
                    expanded = showFontMenu,
                    onDismissRequest = { showFontMenu = false },
                ) {
                    fonts.forEach { family ->
                        DropdownMenuItem(
                            text = { Text(family, lineHeight = 22.sp) },
                            onClick = {
                                selectedFamily = family
                                showFontMenu = false
                            },
                        )
                    }
                }
            }
            OutlinedTextField(
                value = fontSizeText,
                onValueChange = { fontSizeText = it },
                label = { Text("Size (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.width(120.dp),
            )
        }

        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("9", "10", "11", "12", "14", "16", "18", "24").forEach { preset ->
                DialogChipButton(
                    label = "${preset}pt",
                    selected = fontSizeText == preset,
                    onClick = { fontSizeText = preset },
                )
            }
        }

        DialogSectionLabel("Style & Effects")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            DialogChipButton("Bold", bold, { bold = !bold })
            DialogChipButton("Italic", italic, { italic = !italic })
            DialogChipButton("Strike", strike, { strike = !strike })
            DialogChipButton("All Caps", allCaps, {
                allCaps = !allCaps
                if (allCaps) smallCaps = false
            })
            DialogChipButton("Small Caps", smallCaps, {
                smallCaps = !smallCaps
                if (smallCaps) allCaps = false
            })
            DialogChipButton("Subscript", subscript, {
                subscript = !subscript
                if (subscript) superscript = false
            })
            DialogChipButton("Superscript", superscript, {
                superscript = !superscript
                if (superscript) subscript = false
            })
        }

        DialogSectionLabel("Underline")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("none" to "None", "single" to "Single", "double" to "Double", "dotted" to "Dotted", "dash" to "Dashed")
                .forEach { (id, label) ->
                    DialogChipButton(label, underlineStyle == id, { underlineStyle = id })
                }
        }

        DialogSectionLabel("Color & Spacing")
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = colorHex,
                onValueChange = { colorHex = it },
                label = { Text("Font Color (Hex)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = highlightHex,
                onValueChange = { highlightHex = it },
                label = { Text("Highlight (e.g. yellow)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = letterSpacingPt,
                onValueChange = { letterSpacingPt = it },
                label = { Text("Tracking (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ParagraphDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var align by remember { mutableStateOf("left") }
    var lineRule by remember { mutableStateOf("auto") }
    var lineSpacingVal by remember { mutableStateOf("1.15") }
    var beforePt by remember { mutableStateOf("0") }
    var afterPt by remember { mutableStateOf("8") }
    var leftIndentPt by remember { mutableStateOf("0") }
    var rightIndentPt by remember { mutableStateOf("0") }
    var firstLinePt by remember { mutableStateOf("0") }
    var hangingPt by remember { mutableStateOf("0") }
    var contextualSpacing by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }
    var isRunning by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Paragraph",
        subtitle = "Alignment, indentation, and line spacing",
        onDismiss = onDismiss,
        confirmLabel = if (isRunning) "Applying..." else "Apply",
        confirmEnabled = !isRunning,
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                isRunning = true
                isError = false
                val spacingNum = lineSpacingVal.toDoubleOrNull() ?: 1.15
                val lineSpacingJson = if (lineRule == "auto") {
                    JsonPayloadBuilder.obj(
                        "lineRule" to "auto",
                        "multiple" to spacingNum,
                        "beforePt" to (beforePt.toDoubleOrNull() ?: 0.0),
                        "afterPt" to (afterPt.toDoubleOrNull() ?: 0.0),
                    )
                } else {
                    JsonPayloadBuilder.obj(
                        "lineRule" to lineRule,
                        "line" to spacingNum,
                        "beforePt" to (beforePt.toDoubleOrNull() ?: 0.0),
                        "afterPt" to (afterPt.toDoubleOrNull() ?: 0.0),
                    )
                }
                val indentJson = JsonPayloadBuilder.obj(
                    "leftPt" to (leftIndentPt.toDoubleOrNull() ?: 0.0),
                    "rightPt" to (rightIndentPt.toDoubleOrNull() ?: 0.0),
                    "firstLinePt" to firstLinePt.toDoubleOrNull()?.takeIf { it > 0.0 },
                    "hangingPt" to hangingPt.toDoubleOrNull()?.takeIf { it > 0.0 },
                )
                val failure = dispatchBatch(
                    dispatchCommand,
                    listOf(
                        "paragraph.align" to JsonPayloadBuilder.obj("align" to align),
                        "paragraph.lineSpacing" to lineSpacingJson,
                        "paragraph.indent" to indentJson,
                        "paragraph.contextualSpacing" to JsonPayloadBuilder.obj("value" to contextualSpacing),
                    ),
                )
                isRunning = false
                if (failure == null) {
                    onDismiss()
                } else {
                    isError = true
                    status = failure
                }
            }
        },
    ) {
        DialogSectionLabel("Alignment")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("left" to "Left", "center" to "Center", "right" to "Right", "both" to "Justify")
                .forEach { (id, label) ->
                    DialogChipButton(label, align == id, { align = id })
                }
        }

        DialogSectionLabel("Indentation (pt)")
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = leftIndentPt,
                onValueChange = { leftIndentPt = it },
                label = { Text("Left (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = rightIndentPt,
                onValueChange = { rightIndentPt = it },
                label = { Text("Right (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = firstLinePt,
                onValueChange = { firstLinePt = it },
                label = { Text("First Line", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = hangingPt,
                onValueChange = { hangingPt = it },
                label = { Text("Hanging", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }

        DialogSectionLabel("Spacing")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("auto" to "Multiple", "exact" to "Exactly (pt)", "atLeast" to "At Least (pt)")
                .forEach { (id, label) ->
                    DialogChipButton(label, lineRule == id, { lineRule = id })
                }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = lineSpacingVal,
                onValueChange = { lineSpacingVal = it },
                label = { Text(if (lineRule == "auto") "Lines (e.g. 1.15)" else "At (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = beforePt,
                onValueChange = { beforePt = it },
                label = { Text("Before (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = afterPt,
                onValueChange = { afterPt = it },
                label = { Text("After (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            DialogRowLabel("Don't add space between paragraphs of the same style")
            Switch(checked = contextualSpacing, onCheckedChange = { contextualSpacing = it })
        }
    }
}

private data class TabStopDraft(
    val id: Int,
    val positionPt: Double,
    val alignment: String,
    val leader: String,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TabsDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val stops = remember { mutableStateListOf<TabStopDraft>() }
    var nextId by remember { mutableStateOf(1) }
    var posPtText by remember { mutableStateOf("36") }
    var align by remember { mutableStateOf("left") }
    var leader by remember { mutableStateOf("none") }
    var defaultTabPt by remember { mutableStateOf("36") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Tabs",
        subtitle = "Configure paragraph tab stops and default tab spacing",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            ActionTextButton("Clear All", onClick = { stops.clear() })
        },
        onConfirm = {
            scope.launch {
                val stopsJson = JsonPayloadBuilder.array(
                    stops.map { s ->
                        JsonPayloadBuilder.rawJson(
                            JsonPayloadBuilder.obj(
                                "positionTwips" to (s.positionPt * 20.0).roundToInt(),
                                "alignment" to s.alignment,
                                "leader" to s.leader,
                            ),
                        )
                    },
                )
                val cmds = buildList {
                    add("paragraph.tabs" to """{"stops":$stopsJson}""")
                    defaultTabPt.toDoubleOrNull()?.takeIf { it > 0.0 }?.let { defPt ->
                        add("doc.setDefaultTabStop" to JsonPayloadBuilder.obj("pt" to defPt))
                    }
                }
                val failure = dispatchBatch(dispatchCommand, cmds)
                if (failure == null) {
                    onDismiss()
                } else {
                    isError = true
                    status = failure
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = posPtText,
                onValueChange = { posPtText = it },
                label = { Text("Position (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = defaultTabPt,
                onValueChange = { defaultTabPt = it },
                label = { Text("Default Tab (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = {
                    val pt = posPtText.toDoubleOrNull()
                    if (pt == null || pt < 0.0) {
                        isError = true
                        status = "Enter a valid non-negative tab position in points."
                    } else {
                        isError = false
                        status = null
                        stops.add(TabStopDraft(nextId++, pt, align, leader))
                        stops.sortBy { it.positionPt }
                    }
                },
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Set Stop", fontSize = 13.sp, lineHeight = 20.sp)
            }
        }

        DialogSectionLabel("Alignment & Leader")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("left", "center", "right", "decimal", "bar").forEach { a ->
                DialogChipButton(a.replaceFirstChar { it.uppercase() }, align == a, { align = a })
            }
        }
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("none" to "No Leader", "dot" to "Dots (...)", "hyphen" to "Hyphens (---)", "underscore" to "Line (___)")
                .forEach { (id, lbl) ->
                    DialogChipButton(lbl, leader == id, { leader = id })
                }
        }

        DialogSectionLabel("Configured Tab Stops")
        StationaryBorderedLazyList(
            height = 170.dp,
            emptyText = "No custom tab stops. Add one above or apply to clear.",
            isEmpty = stops.isEmpty(),
        ) {
            items(stops, key = { it.id }) { stop ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    DialogRowLabel("${stop.positionPt} pt  •  ${stop.alignment}  •  leader: ${stop.leader}")
                    ActionTextButton("Remove", onClick = { stops.removeAll { it.id == stop.id } })
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BordersAndShadingDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var top by remember { mutableStateOf(true) }
    var bottom by remember { mutableStateOf(true) }
    var left by remember { mutableStateOf(true) }
    var right by remember { mutableStateOf(true) }
    var borderStyle by remember { mutableStateOf("single") }
    var widthEighths by remember { mutableStateOf("6") }
    var borderColor by remember { mutableStateOf("000000") }
    var shadingFill by remember { mutableStateOf("clear") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Borders and Shading",
        subtitle = "Apply paragraph borders and background fill",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val sz = (widthEighths.toIntOrNull() ?: 6).coerceIn(1, 96)
                val col = borderColor.trim().removePrefix("#").ifEmpty { "auto" }
                val activeEdges = buildList {
                    if (top) add("top")
                    if (bottom) add("bottom")
                    if (left) add("left")
                    if (right) add("right")
                }
                val edgesJson = JsonPayloadBuilder.array(
                    activeEdges.map { edgeName ->
                        JsonPayloadBuilder.rawJson(
                            JsonPayloadBuilder.obj(
                                "edge" to edgeName,
                                "val" to borderStyle,
                                "sizeEighthsPt" to sz,
                                "spacePt" to 4,
                                "color" to col,
                            ),
                        )
                    },
                )
                val fillNormalized = shadingFill.trim().removePrefix("#").ifEmpty { "clear" }
                val cmds = listOf(
                    "paragraph.borders" to """{"edges":$edgesJson}""",
                    "paragraph.shading" to JsonPayloadBuilder.obj("fill" to fillNormalized),
                )
                val failure = dispatchBatch(dispatchCommand, cmds)
                if (failure == null) {
                    onDismiss()
                } else {
                    isError = true
                    status = failure
                }
            }
        },
    ) {
        DialogSectionLabel("Edges")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            DialogChipButton("Top", top, { top = !top })
            DialogChipButton("Bottom", bottom, { bottom = !bottom })
            DialogChipButton("Left", left, { left = !left })
            DialogChipButton("Right", right, { right = !right })
        }

        DialogSectionLabel("Style")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("single" to "Single", "double" to "Double", "dashed" to "Dashed", "dotted" to "Dotted", "none" to "None")
                .forEach { (id, lbl) ->
                    DialogChipButton(lbl, borderStyle == id, { borderStyle = id })
                }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = widthEighths,
                onValueChange = { widthEighths = it },
                label = { Text("Width (1/8 pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = borderColor,
                onValueChange = { borderColor = it },
                label = { Text("Border Color (Hex)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = shadingFill,
                onValueChange = { shadingFill = it },
                label = { Text("Shading Fill (Hex/clear)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PageSetupDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var original by remember { mutableStateOf<JSONObject?>(null) }
    var preset by remember { mutableStateOf("current") }
    var orientation by remember { mutableStateOf("") }
    var marginTopPt by remember { mutableStateOf("") }
    var marginBottomPt by remember { mutableStateOf("") }
    var marginLeftPt by remember { mutableStateOf("") }
    var marginRightPt by remember { mutableStateOf("") }
    var columnsCount by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }

    LaunchedEffect(Unit) {
        dispatchCommand("section.readPageSetup", "{}").mapCatching { raw ->
            val root = JSONObject(raw)
            val data = root.optJSONObject("data") ?: root
            orientation = if (data.getInt("width") > data.getInt("height")) "landscape" else "portrait"
            marginTopPt = (data.getInt("top") / 20.0).toString()
            marginBottomPt = (data.getInt("bottom") / 20.0).toString()
            marginLeftPt = (data.getInt("left") / 20.0).toString()
            marginRightPt = (data.getInt("right") / 20.0).toString()
            columnsCount = data.getInt("columns").toString()
            original = data
        }.onFailure { status = it.message ?: it.toString() }
    }
    val patch = original?.let {
        pageSetupPatch(it, preset, orientation, columnsCount, listOf(marginTopPt, marginBottomPt, marginLeftPt, marginRightPt))
    }
    val invalid = original != null && patch == null
    TabletDialogFrame(
        title = stringResource(R.string.ux_page),
        subtitle = stringResource(R.string.ux_paper),
        onDismiss = onDismiss,
        confirmLabel = stringResource(R.string.locale_apply),
        confirmEnabled = !saving && patch != null && patch.length() > 0,
        statusMessage = if (invalid) stringResource(R.string.ux_invalid_page) else status,
        isErrorStatus = invalid || status != null,
        onConfirm = {
            if (!saving && patch != null && patch.length() > 0) {
                saving = true
                scope.launch {
                    dispatchCommand("section.pageSetupExtended", patch.toString())
                        .onSuccess { onDismiss() }
                        .onFailure { status = it.message ?: it.toString() }
                    saving = false
                }
            }
        },
    ) {
        DialogSectionLabel(stringResource(R.string.ux_paper))
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
(listOf("current" to (original?.let { "${it.getInt("width") / 20.0} × ${it.getInt("height") / 20.0} pt" } ?: "…")) +
            listOf("letter" to "Letter", "a4" to "A4", "legal" to "Legal", "a5" to "A5", "b5" to "B5", "tabloid" to "Tabloid").filter { original?.getJSONObject("presets")?.has(it.first) == true })
                .forEach { (id, lbl) ->
                    DialogChipButton(lbl, preset == id, { preset = id })
                }
        }

        DialogSectionLabel(stringResource(R.string.ux_orientation))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton(stringResource(R.string.ux_portrait), orientation == "portrait", { orientation = "portrait" })
            DialogChipButton(stringResource(R.string.ux_landscape), orientation == "landscape", { orientation = "landscape" })
        }

        DialogSectionLabel(stringResource(R.string.ux_margins))
        FlowRow(
            maxItemsInEachRow = 2,
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            OutlinedTextField(
                value = marginTopPt,
                onValueChange = { marginTopPt = it },
                label = { Text(stringResource(R.string.ux_top), lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = marginBottomPt,
                onValueChange = { marginBottomPt = it },
                label = { Text(stringResource(R.string.ux_bottom), lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = marginLeftPt,
                onValueChange = { marginLeftPt = it },
                label = { Text(stringResource(R.string.ux_left), lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = marginRightPt,
                onValueChange = { marginRightPt = it },
                label = { Text(stringResource(R.string.ux_right), lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }

        OutlinedTextField(
            value = columnsCount,
            onValueChange = { columnsCount = it },
            label = { Text(stringResource(R.string.ux_columns), lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.width(160.dp),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PageBordersDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var borderStyle by remember { mutableStateOf("single") }
    var colorHex by remember { mutableStateOf("000000") }
    var widthEighths by remember { mutableStateOf("12") }
    var offsetFrom by remember { mutableStateOf("page") }
    var displayPages by remember { mutableStateOf("allPages") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Page Borders",
        subtitle = "Section page border style and scope",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val sz = (widthEighths.toIntOrNull() ?: 12).coerceIn(1, 96)
                val col = colorHex.trim().removePrefix("#").ifEmpty { "000000" }
                val edgesJson = JsonPayloadBuilder.array(
                    listOf("top", "bottom", "left", "right").map { edgeName ->
                        JsonPayloadBuilder.rawJson(
                            JsonPayloadBuilder.obj(
                                "edge" to edgeName,
                                "val" to borderStyle,
                                "sizeEighthsPt" to sz,
                                "spacePt" to 24,
                                "color" to col,
                            ),
                        )
                    },
                )
                val payload = """{"offsetFrom":"$offsetFrom","display":"$displayPages","zOrder":"front","edges":$edgesJson}"""
                val res = dispatchCommand("section.pageBorders", payload)
                res.onSuccess { onDismiss() }.onFailure { err ->
                    isError = true
                    status = err.message ?: "Failed to update page borders"
                }
            }
        },
    ) {
        DialogSectionLabel("Style")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("single" to "Single", "double" to "Double", "dashed" to "Dashed", "dotted" to "Dotted", "none" to "None")
                .forEach { (id, lbl) ->
                    DialogChipButton(lbl, borderStyle == id, { borderStyle = id })
                }
        }

        DialogSectionLabel("Apply To")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf("allPages" to "Whole Section", "firstPage" to "First Page Only", "notFirstPage" to "All Except First")
                .forEach { (id, lbl) ->
                    DialogChipButton(lbl, displayPages == id, { displayPages = id })
                }
        }

        DialogSectionLabel("Measure From")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("Edge of Page", offsetFrom == "page", { offsetFrom = "page" })
            DialogChipButton("Text", offsetFrom == "text", { offsetFrom = "text" })
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = widthEighths,
                onValueChange = { widthEighths = it },
                label = { Text("Width (1/8 pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = colorHex,
                onValueChange = { colorHex = it },
                label = { Text("Color (Hex)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

private data class StyleSummaryItem(
    val styleId: String,
    val name: String,
    val kind: String,
)

@Composable
private fun StylesManagerDialog(
    dispatchCommand: CommandDispatcher,
    onOpenNewOrModify: (modifyStyleId: String?) -> Unit,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var styles by remember { mutableStateOf<List<StyleSummaryItem>>(emptyList()) }
    var selectedStyleId by remember { mutableStateOf("Normal") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    fun reloadStyles() {
        scope.launch {
            dispatchCommand("style.list", "{}").onSuccess { raw ->
                val parsed = parseStyleListJson(raw)
                styles = parsed
                if (parsed.isNotEmpty() && parsed.none { it.styleId == selectedStyleId }) {
                    selectedStyleId = parsed.first().styleId
                }
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    LaunchedEffect(Unit) { reloadStyles() }

    TabletDialogFrame(
        title = "Styles Manager",
        subtitle = "Apply, update, create, or delete document styles",
        onDismiss = onDismiss,
        confirmLabel = "Apply Selected",
        confirmEnabled = selectedStyleId.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            ActionTextButton("New Style", onClick = { onOpenNewOrModify(null) })
            ActionTextButton("Modify", onClick = { onOpenNewOrModify(selectedStyleId) })
        },
        onConfirm = {
            scope.launch {
                dispatchCommand(
                    "style.apply",
                    JsonPayloadBuilder.obj("styleId" to selectedStyleId),
                ).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        StationaryBorderedLazyList(
            height = 240.dp,
            emptyText = "No styles loaded.",
            isEmpty = styles.isEmpty(),
        ) {
            items(styles, key = { it.styleId }) { item ->
                val isSelected = item.styleId == selectedStyleId
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { selectedStyleId = item.styleId }
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = item.name,
                            style = MaterialTheme.typography.bodyLarge.copy(
                                fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                                lineHeight = 24.sp,
                            ),
                            color = if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                        )
                        Text(
                            text = "${item.styleId} (${item.kind})",
                            style = MaterialTheme.typography.labelMedium.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    ActionTextButton(
                        label = "Update",
                        onClick = {
                            scope.launch {
                                dispatchCommand(
                                    "style.updateFromSelection",
                                    JsonPayloadBuilder.obj("styleId" to item.styleId),
                                ).onSuccess {
                                    isError = false
                                    status = "Updated ${item.name} from selection."
                                }.onFailure { err ->
                                    isError = true
                                    status = err.message
                                }
                            }
                        },
                    )
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
    }
}

@Composable
private fun NewOrModifyStyleDialog(
    modifyStyleId: String?,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val isModify = !modifyStyleId.isNullOrBlank()
    var styleId by remember { mutableStateOf(modifyStyleId ?: "CustomStyle1") }
    var name by remember { mutableStateOf(modifyStyleId ?: "Custom Style 1") }
    var basedOn by remember { mutableStateOf("Normal") }
    var nextStyle by remember { mutableStateOf("Normal") }
    var quickStyle by remember { mutableStateOf(true) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = if (isModify) "Modify Style" else "Create New Style",
        subtitle = if (isModify) "Update style properties for $modifyStyleId" else "Define a new paragraph style",
        onDismiss = onDismiss,
        confirmLabel = if (isModify) "Save Style" else "Create Style",
        confirmEnabled = styleId.isNotBlank() && name.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val cmdId = if (isModify) "style.modify" else "style.create"
                val payload = JsonPayloadBuilder.obj(
                    "styleId" to styleId.trim(),
                    "name" to name.trim(),
                    "basedOn" to basedOn.trim().ifEmpty { null },
                    "next" to nextStyle.trim().ifEmpty { null },
                    "quickStyle" to quickStyle,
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
        OutlinedTextField(
            value = styleId,
            onValueChange = { styleId = it },
            enabled = !isModify,
            label = { Text("Style ID", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = name,
            onValueChange = { name = it },
            label = { Text("Display Name", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = basedOn,
                onValueChange = { basedOn = it },
                label = { Text("Based On", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = nextStyle,
                onValueChange = { nextStyle = it },
                label = { Text("Style for Following Paragraph", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Checkbox(checked = quickStyle, onCheckedChange = { quickStyle = it })
            DialogRowLabel("Add to Quick Styles gallery")
        }
    }
}

@Composable
private fun TableStyleDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var styleId by remember { mutableStateOf("TableGrid") }
    var name by remember { mutableStateOf("Table Grid") }
    var rowBandSize by remember { mutableStateOf("1") }
    var colBandSize by remember { mutableStateOf("1") }
    var cellFillHex by remember { mutableStateOf("F2F4F8") }
    var tblFillHex by remember { mutableStateOf("") }
    var createNew by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Table Style",
        subtitle = "Customize or create a table style",
        onDismiss = onDismiss,
        confirmLabel = if (createNew) "Create Table Style" else "Modify Table Style",
        confirmEnabled = styleId.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val cmdId = if (createNew) "style.createTableStyle" else "style.modifyTableStyle"
                val payload = JsonPayloadBuilder.obj(
                    "styleId" to styleId.trim(),
                    "name" to name.trim().ifEmpty { styleId.trim() },
                    "rowBandSize" to (rowBandSize.toIntOrNull() ?: 1).coerceIn(1, 10),
                    "colBandSize" to (colBandSize.toIntOrNull() ?: 1).coerceIn(1, 10),
                    "cellFillHex" to cellFillHex.trim().removePrefix("#").ifEmpty { null },
                    "tblFillHex" to tblFillHex.trim().removePrefix("#").ifEmpty { null },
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
            DialogChipButton("Modify Existing", !createNew, { createNew = false })
            DialogChipButton("Create New", createNew, { createNew = true })
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = styleId,
                onValueChange = { styleId = it },
                label = { Text("Table Style ID", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                label = { Text("Name", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = rowBandSize,
                onValueChange = { rowBandSize = it },
                label = { Text("Row Band Size", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = colBandSize,
                onValueChange = { colBandSize = it },
                label = { Text("Col Band Size", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = cellFillHex,
                onValueChange = { cellFillHex = it },
                label = { Text("Cell Fill (Hex)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = tblFillHex,
                onValueChange = { tblFillHex = it },
                label = { Text("Table Fill (Hex)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MultilevelListDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var ilvl by remember { mutableStateOf(0) }
    var numFmt by remember { mutableStateOf("decimal") }
    var lvlText by remember { mutableStateOf("%1.") }
    var startAt by remember { mutableStateOf("1") }
    var suff by remember { mutableStateOf("tab") }
    var isLegal by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Multilevel List",
        subtitle = "Configure outline numbering per level (1–9)",
        onDismiss = onDismiss,
        confirmLabel = "Apply Level",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "ilvl" to ilvl,
                    "numFmt" to numFmt,
                    "lvlText" to lvlText,
                    "start" to (startAt.toIntOrNull() ?: 1).coerceAtLeast(0),
                    "suff" to suff,
                    "isLgl" to isLegal,
                )
                dispatchCommand("list.multilevel", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel("Level")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            (0..8).forEach { lvl ->
                DialogChipButton(
                    label = "${lvl + 1}",
                    selected = ilvl == lvl,
                    onClick = {
                        ilvl = lvl
                        lvlText = "%${lvl + 1}."
                    },
                )
            }
        }

        DialogSectionLabel("Number Format")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                "decimal" to "1, 2, 3",
                "lowerLetter" to "a, b, c",
                "upperLetter" to "A, B, C",
                "lowerRoman" to "i, ii, iii",
                "upperRoman" to "I, II, III",
                "bullet" to "Bullet",
            ).forEach { (id, lbl) ->
                DialogChipButton(lbl, numFmt == id, { numFmt = id })
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = lvlText,
                onValueChange = { lvlText = it },
                label = { Text("Format String (e.g. %1.%2.)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1.5f),
            )
            OutlinedTextField(
                value = startAt,
                onValueChange = { startAt = it },
                label = { Text("Start At", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }

        DialogSectionLabel("Follow Number With")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("tab" to "Tab", "space" to "Space", "nothing" to "Nothing").forEach { (id, lbl) ->
                DialogChipButton(lbl, suff == id, { suff = id })
            }
        }

        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = isLegal, onCheckedChange = { isLegal = it })
            DialogRowLabel("Legal style numbering")
        }
    }
}

@Composable
private fun DropCapDialog(
    state: DialogHostState,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var mode by remember { mutableStateOf("dropped") }
    var lines by remember { mutableStateOf("3") }
    var distancePt by remember { mutableStateOf("0") }
    var charCount by remember { mutableStateOf("1") }
    var fontFamily by remember { mutableStateOf(state.availableFonts.firstOrNull() ?: "") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Drop Cap",
        subtitle = "Style the opening characters of the active paragraph",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "mode" to mode,
                    "lines" to (lines.toIntOrNull() ?: 3).coerceIn(1, 10),
                    "distancePt" to (distancePt.toDoubleOrNull() ?: 0.0).coerceIn(0.0, 72.0),
                    "charCount" to (charCount.toIntOrNull() ?: 1).coerceIn(1, 10),
                    "fontFamily" to fontFamily.trim().ifEmpty { null },
                )
                dispatchCommand("paragraph.dropCap", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel("Position")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("None", mode == "none", { mode = "none" })
            DialogChipButton("Dropped", mode == "dropped", { mode = "dropped" })
            DialogChipButton("In Margin", mode == "inMargin", { mode = "inMargin" })
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = lines,
                onValueChange = { lines = it },
                label = { Text("Lines to Drop (1-10)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = distancePt,
                onValueChange = { distancePt = it },
                label = { Text("Distance (pt)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = charCount,
                onValueChange = { charCount = it },
                label = { Text("Characters", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        OutlinedTextField(
            value = fontFamily,
            onValueChange = { fontFamily = it },
            label = { Text("Font Family (optional)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LineNumbersDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var mode by remember { mutableStateOf("continuous") }
    var startAt by remember { mutableStateOf("1") }
    var countBy by remember { mutableStateOf("1") }
    var distanceTwips by remember { mutableStateOf("360") }
    var wholeDocument by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Line Numbers",
        subtitle = "Section line numbering options",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = if (mode == "none") {
                    JsonPayloadBuilder.obj(
                        "mode" to "none",
                        "wholeDocument" to wholeDocument,
                    )
                } else {
                    JsonPayloadBuilder.obj(
                        "mode" to mode,
                        "start" to (startAt.toIntOrNull() ?: 1).coerceAtLeast(1),
                        "countBy" to (countBy.toIntOrNull() ?: 1).coerceAtLeast(1),
                        "distanceTwips" to (distanceTwips.toIntOrNull() ?: 360).coerceAtLeast(0),
                        "wholeDocument" to wholeDocument,
                    )
                }
                dispatchCommand("layout.lineNumbers", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel("Numbering Mode")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                "none" to "None",
                "continuous" to "Continuous",
                "restartPage" to "Restart Each Page",
                "restartSection" to "Restart Each Section",
            ).forEach { (id, lbl) ->
                DialogChipButton(lbl, mode == id, { mode = id })
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = startAt,
                onValueChange = { startAt = it },
                enabled = mode != "none",
                label = { Text("Start At", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = countBy,
                onValueChange = { countBy = it },
                enabled = mode != "none",
                label = { Text("Count By", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = distanceTwips,
                onValueChange = { distanceTwips = it },
                enabled = mode != "none",
                label = { Text("Distance (twips)", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }

        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = wholeDocument, onCheckedChange = { wholeDocument = it })
            DialogRowLabel("Apply to whole document")
        }
    }
}

private suspend fun dispatchBatch(
    dispatchCommand: CommandDispatcher,
    commands: List<Pair<String, String>>,
): String? {
    for ((cmdId, json) in commands) {
        val result = dispatchCommand(cmdId, json)
        if (result.isFailure) {
            return result.exceptionOrNull()?.message ?: "Command `$cmdId` failed"
        }
    }
    return null
}

private fun parseStyleListJson(rawJson: String): List<StyleSummaryItem> = runCatching {
    val root = JSONObject(rawJson)
    val data = root.optJSONObject("data") ?: root
    val arr = data.optJSONArray("styles") ?: return emptyList()
    buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val id = obj.optString("styleId", "").ifEmpty { obj.optString("style_id", "") }
            if (id.isBlank()) continue
            val name = obj.optString("name", id).ifBlank { id }
            val kind = obj.optString("kind", "paragraph")
            add(StyleSummaryItem(styleId = id, name = name, kind = kind))
        }
    }
}.getOrDefault(emptyList())

internal fun marginTwips(input: String): Int? {
    val value = input.trim().replace(',', '.')
    if (!Regex("""(?:[0-9]+(?:[.][0-9]+)?|[.][0-9]+)""").matches(value)) return null
    return value.toDoubleOrNull()?.takeIf { it in 0.0..1584.0 }?.let { (it * 20).roundToInt() }
}

internal fun pageSetupPatch(
    original: JSONObject,
    preset: String,
    orientation: String,
    count: String,
    margins: List<String>,
): JSONObject? {
    val patch = JSONObject()
    val cols = count.toIntOrNull()?.takeIf { it in 1..12 } ?: return null
    val twips = margins.map { marginTwips(it) ?: return null }
    val paper = original.getJSONObject("presets").optJSONArray(preset)
    val oldWidth = original.getInt("width")
    val oldHeight = original.getInt("height")
    val w = paper?.getInt(0) ?: oldWidth
    val h = paper?.getInt(1) ?: oldHeight
    val landscape = orientation == "landscape"
    val width = if (landscape) maxOf(w, h) else minOf(w, h)
    val height = if (landscape) minOf(w, h) else maxOf(w, h)
    if (twips[0] + twips[1] >= height ||
        twips[2] + twips[3] + original.getInt("gutter") + (cols - 1) * original.optInt("space", 0) >= width
    ) return null
    if (landscape != (oldWidth > oldHeight)) patch.put("orientation", orientation)
    if (paper != null && (width != oldWidth || height != oldHeight)) {
        patch.put("pageWidthTwips", width).put("pageHeightTwips", height)
    }
    listOf("Top", "Bottom", "Left", "Right").forEachIndexed { index, side ->
        if (twips[index] != original.getInt(side.lowercase())) patch.put("margin${side}Twips", twips[index])
    }
    if (cols != original.getInt("columns")) {
        val columns = JSONObject().put("count", cols).put("separator", original.getBoolean("separator"))
        if (!original.isNull("space")) columns.put("spaceTwips", original.getInt("space"))
        patch.put("columns", columns)
    }
    if (patch.length() > 0) {
        patch.put("expectedAnchor", original.getString("anchor")).put("expectedRevision", original.getString("revision"))
    }
    return patch
}
