package dev.rocx.panes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.RotateRight
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Crop
import androidx.compose.material.icons.outlined.Flip
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.ui.AscenderSafeText
import dev.rocx.ui.BorderedScrollList
import dev.rocx.ui.ScrollbarContainer
import kotlin.math.roundToInt

private const val EMU_PER_PT = 12700.0

private val IMAGE_WRAP_OPTIONS = listOf(
    "inline" to "Inline",
    "square" to "Square",
    "tight" to "Tight",
    "through" to "Through",
    "inFrontOfText" to "In Front",
    "behindText" to "Behind",
)

private val CELL_FILL_SWATCHES = listOf(
    "clear" to Color.Transparent,
    "EEF2FF" to Color(0xFFEEF2FF),
    "ECFDF5" to Color(0xFFECFDF5),
    "FEF3C7" to Color(0xFFFEF3C7),
    "FEE2E2" to Color(0xFFFEE2E2),
    "E2E8F0" to Color(0xFFE2E8F0),
)

/**
 * Image properties side pane editing wrap style, rotation/flips, opacity, crop margins,
 * and accessibility alt text / decorative flag.
 */
@Composable
fun ImageSettingsPane(
    snapshot: ImageSettingsSnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!snapshot.hasSelection || snapshot.drawingId == null) {
        BoxEmptyPaneMessage(
            text = "Select an image in the document to inspect or edit its wrapping, crop, opacity, and alt text.",
            modifier = modifier,
        )
        return
    }

    val drawingId = snapshot.drawingId
    var opacitySlider by remember(drawingId, snapshot.opacityPct) {
        mutableFloatStateOf(snapshot.opacityPct.toFloat().coerceIn(0f, 100f))
    }
    var cropLeftText by remember(drawingId, snapshot.crop) {
        mutableStateOf(snapshot.crop.left.toString())
    }
    var cropTopText by remember(drawingId, snapshot.crop) {
        mutableStateOf(snapshot.crop.top.toString())
    }
    var cropRightText by remember(drawingId, snapshot.crop) {
        mutableStateOf(snapshot.crop.right.toString())
    }
    var cropBottomText by remember(drawingId, snapshot.crop) {
        mutableStateOf(snapshot.crop.bottom.toString())
    }
    var altTextDraft by remember(drawingId, snapshot.altText) {
        mutableStateOf(snapshot.altText)
    }
    var decorativeDraft by remember(drawingId, snapshot.decorative) {
        mutableStateOf(snapshot.decorative)
    }

    LaunchedEffect(snapshot.altText) {
        altTextDraft = snapshot.altText
    }

    val widthPt = (snapshot.widthEmu / EMU_PER_PT).roundToInt()
    val heightPt = (snapshot.heightEmu / EMU_PER_PT).roundToInt()

    ScrollbarContainer(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        PaneSectionCard(title = "Size & Selection") {
            AscenderSafeText(
                text = "Dimensions: $widthPt pt x $heightPt pt",
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
            )
            AscenderSafeText(
                text = "Rotation: ${(snapshot.rotation60k / 60000)} deg",
                fontSize = 12.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

        PaneSectionCard(title = "Text Wrapping") {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                IMAGE_WRAP_OPTIONS.forEach { (modeId, label) ->
                    FilterChip(
                        selected = snapshot.wrapStyle == modeId,
                        onClick = {
                            onExecuteCommand(
                                "image.wrap",
                                """{"drawingId":$drawingId,"mode":${jsonQuote(modeId)}}""",
                            )
                        },
                        enabled = !isBusy,
                        label = { AscenderSafeText(text = label, fontSize = 11.sp) },
                    )
                }
            }
        }

        PaneSectionCard(title = "Transform") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                OutlinedButton(
                    onClick = {
                        val nextRot = (snapshot.rotation60k + 5_400_000) % 21_600_000
                        onExecuteCommand(
                            "image.transform",
                            """{"drawingId":$drawingId,"rotation60k":$nextRot}""",
                        )
                    },
                    enabled = !isBusy,
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.RotateRight,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(modifier = Modifier.width(4.dp))
                    AscenderSafeText(text = "90 deg", fontSize = 12.sp)
                }
                FilterChip(
                    selected = snapshot.flipH,
                    onClick = {
                        onExecuteCommand(
                            "image.transform",
                            """{"drawingId":$drawingId,"flipH":${!snapshot.flipH}}""",
                        )
                    },
                    enabled = !isBusy,
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.Outlined.Flip,
                            contentDescription = null,
                            modifier = Modifier.size(15.dp),
                        )
                    },
                    label = { AscenderSafeText(text = "Flip H", fontSize = 11.sp) },
                )
                FilterChip(
                    selected = snapshot.flipV,
                    onClick = {
                        onExecuteCommand(
                            "image.transform",
                            """{"drawingId":$drawingId,"flipV":${!snapshot.flipV}}""",
                        )
                    },
                    enabled = !isBusy,
                    label = { AscenderSafeText(text = "Flip V", fontSize = 11.sp) },
                )
            }
        }

        PaneSectionCard(title = "Opacity (${opacitySlider.roundToInt()}%)") {
            Slider(
                value = opacitySlider,
                onValueChange = { opacitySlider = it },
                onValueChangeFinished = {
                    onExecuteCommand(
                        "image.opacity",
                        """{"drawingId":$drawingId,"opacityPct":${opacitySlider.roundToInt()}}""",
                    )
                },
                valueRange = 0f..100f,
                enabled = !isBusy,
            )
        }

        PaneSectionCard(title = "Crop Margins (1/1000 %)") {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                OutlinedTextField(
                    value = cropLeftText,
                    onValueChange = { cropLeftText = it },
                    label = { AscenderSafeText(text = "Left", fontSize = 11.sp) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
                OutlinedTextField(
                    value = cropTopText,
                    onValueChange = { cropTopText = it },
                    label = { AscenderSafeText(text = "Top", fontSize = 11.sp) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                OutlinedTextField(
                    value = cropRightText,
                    onValueChange = { cropRightText = it },
                    label = { AscenderSafeText(text = "Right", fontSize = 11.sp) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
                OutlinedTextField(
                    value = cropBottomText,
                    onValueChange = { cropBottomText = it },
                    label = { AscenderSafeText(text = "Bottom", fontSize = 11.sp) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(
                    onClick = {
                        val l = cropLeftText.toIntOrNull() ?: 0
                        val t = cropTopText.toIntOrNull() ?: 0
                        val r = cropRightText.toIntOrNull() ?: 0
                        val b = cropBottomText.toIntOrNull() ?: 0
                        onExecuteCommand(
                            "image.crop",
                            """{"drawingId":$drawingId,"left":$l,"top":$t,"right":$r,"bottom":$b}""",
                        )
                    },
                    enabled = !isBusy,
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Crop,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(modifier = Modifier.width(4.dp))
                    AscenderSafeText(text = "Apply Crop", fontSize = 12.sp)
                }
                OutlinedButton(
                    onClick = {
                        cropLeftText = "0"
                        cropTopText = "0"
                        cropRightText = "0"
                        cropBottomText = "0"
                        onExecuteCommand(
                            "image.crop",
                            """{"drawingId":$drawingId,"left":0,"top":0,"right":0,"bottom":0}""",
                        )
                    },
                    enabled = !isBusy,
                ) {
                    AscenderSafeText(text = "Reset", fontSize = 12.sp)
                }
            }
        }

        PaneSectionCard(title = "Accessibility") {
            OutlinedTextField(
                value = altTextDraft,
                onValueChange = { altTextDraft = it },
                label = { AscenderSafeText(text = "Alt Text", fontSize = 12.sp) },
                maxLines = 3,
                enabled = !isBusy,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                AscenderSafeText(text = "Mark as decorative", fontSize = 12.sp)
                Switch(
                    checked = decorativeDraft,
                    onCheckedChange = { decorativeDraft = it },
                    enabled = !isBusy,
                )
            }
            Button(
                onClick = {
                    onExecuteCommand(
                        "image.metadata",
                        """{"drawingId":$drawingId,"altText":${jsonQuote(altTextDraft)},"decorative":$decorativeDraft}""",
                    )
                },
                enabled = !isBusy,
                modifier = Modifier.fillMaxWidth(),
            ) {
                AscenderSafeText(text = "Save Alt Text", fontSize = 13.sp)
            }
        }
    }
}

/**
 * Table properties side pane adjusting AutoFit, Repeat Header Row, Cell Vertical Alignment,
 * Cell Fill swatch, Row Height, and Table Style.
 */
@Composable
fun TableSettingsPane(
    snapshot: TableSettingsSnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!snapshot.hasSelection || snapshot.tableId == null) {
        BoxEmptyPaneMessage(
            text = "Place the cursor inside a table to adjust table styles, AutoFit, header repeat, and cell formatting.",
            modifier = modifier,
        )
        return
    }

    val tableId = snapshot.tableId
    val rowId = snapshot.rowId
    val cellId = snapshot.cellId
    val colWidthPt = snapshot.colWidthTwips?.let { (it / 20.0).roundToInt() }

    ScrollbarContainer(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        PaneSectionCard(title = "Active Table") {
            AscenderSafeText(
                text = "Column ${snapshot.colIndex + 1} of ${snapshot.colCount}" +
                    if (colWidthPt != null) " (${colWidthPt} pt)" else "",
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                AscenderSafeText(text = "AutoFit Columns", fontSize = 12.sp)
                Switch(
                    checked = snapshot.autoFit,
                    onCheckedChange = { next ->
                        onExecuteCommand(
                            "table.advancedProperties",
                            """{"tableId":$tableId,"autoFit":$next}""",
                        )
                    },
                    enabled = !isBusy,
                )
            }

            if (rowId != null) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    AscenderSafeText(text = "Repeat Header Row", fontSize = 12.sp)
                    Switch(
                        checked = snapshot.repeatHeaderRow,
                        onCheckedChange = { next ->
                            onExecuteCommand(
                                "table.rowProperties",
                                """{"rowId":$rowId,"isHeader":$next}""",
                            )
                        },
                        enabled = !isBusy,
                    )
                }
            }
        }

        if (cellId != null) {
            PaneSectionCard(title = "Cell Vertical Alignment") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    listOf("top" to "Top", "center" to "Center", "bottom" to "Bottom").forEach { (id, label) ->
                        FilterChip(
                            selected = snapshot.cellVAlign == id,
                            onClick = {
                                onExecuteCommand(
                                    "table.cellAlign",
                                    """{"cellId":$cellId,"align":${jsonQuote(id)}}""",
                                )
                            },
                            enabled = !isBusy,
                            label = { AscenderSafeText(text = label, fontSize = 11.sp) },
                        )
                    }
                }
            }

            PaneSectionCard(title = "Cell Fill Color") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    CELL_FILL_SWATCHES.forEach { (hex, color) ->
                        val isSelected = snapshot.cellFillHex.equals(hex, ignoreCase = true)
                        Box(
                            modifier = Modifier
                                .size(28.dp)
                                .clip(CircleShape)
                                .background(
                                    if (hex == "clear") MaterialTheme.colorScheme.surface else color,
                                )
                                .border(
                                    width = if (isSelected) 2.dp else 1.dp,
                                    color = if (isSelected) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.outlineVariant
                                    },
                                    shape = CircleShape,
                                )
                                .clickable(enabled = !isBusy) {
                                    onExecuteCommand(
                                        "table.cellFill",
                                        """{"cellId":$cellId,"fillHex":${jsonQuote(hex)}}""",
                                    )
                                },
                            contentAlignment = Alignment.Center,
                        ) {
                            if (hex == "clear") {
                                AscenderSafeText(text = "x", fontSize = 11.sp)
                            }
                        }
                    }
                }
            }
        }

        if (rowId != null) {
            PaneSectionCard(title = "Row Height") {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    listOf(
                        null to "Auto",
                        480 to "24 pt",
                        720 to "36 pt",
                        1080 to "54 pt",
                    ).forEach { (twips, label) ->
                        FilterChip(
                            selected = snapshot.rowHeightTwips == twips,
                            onClick = {
                                val payload = if (twips == null) {
                                    """{"rowId":$rowId,"heightTwips":null,"rule":"auto"}"""
                                } else {
                                    """{"rowId":$rowId,"heightTwips":$twips,"rule":"atLeast"}"""
                                }
                                onExecuteCommand("table.rowProperties", payload)
                            },
                            enabled = !isBusy,
                            label = { AscenderSafeText(text = label, fontSize = 11.sp) },
                        )
                    }
                }
            }
        }

        PaneSectionCard(title = "Table Styles") {
            BorderedScrollList(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(180.dp),
                isEmpty = snapshot.tableStyles.isEmpty(),
                emptyContent = {
                    AscenderSafeText(
                        text = "No table styles defined.",
                        fontSize = 12.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                },
            ) {
                items(
                    items = snapshot.tableStyles,
                    key = { it.styleId },
                ) { style ->
                    val isSelected = style.styleId == snapshot.styleId
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(enabled = !isBusy) {
                                onExecuteCommand(
                                    "table.properties",
                                    """{"tableId":$tableId,"styleId":${jsonQuote(style.styleId)}}""",
                                )
                            }
                            .padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        AscenderSafeText(
                            text = style.name,
                            fontSize = 12.sp,
                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        if (isSelected) {
                            Icon(
                                imageVector = Icons.Outlined.Check,
                                contentDescription = "Selected table style",
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                    HorizontalDivider(
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f),
                    )
                }
            }
        }
    }
}

@Composable
private fun BoxEmptyPaneMessage(
    text: String,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier
            .fillMaxSize()
            .padding(16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        ) {
            AscenderSafeText(
                text = text,
                fontSize = 13.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(14.dp),
            )
        }
    }
}

@Composable
private fun PaneSectionCard(
    title: String,
    content: @Composable () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            AscenderSafeText(
                text = title,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.primary,
            )
            content()
        }
    }
}
