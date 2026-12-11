package dev.rocx.chrome

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.Redo
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.LightMode
import androidx.compose.material.icons.outlined.Save
import androidx.compose.material.icons.outlined.SwapHoriz
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.ui.AscenderSafeText
import dev.rocx.ui.BorderedScrollList
import dev.rocx.ui.ChromeSlotButton
import uniffi.rocx_android.AndroidChromeSlot

/**
 * Top-level chrome presentation mode matching Rust `ChromeMode`.
 */
enum class ChromeMode(val id: String, val label: String) {
    RIBBON("ribbon", "Ribbon"),
    CLASSIC("classic", "Classic"),
    ;

    fun toggled(): ChromeMode = when (this) {
        RIBBON -> CLASSIC
        CLASSIC -> RIBBON
    }

    companion object {
        fun fromId(id: String): ChromeMode =
            entries.firstOrNull { it.id.equals(id.trim(), ignoreCase = true) } ?: RIBBON
    }
}

/**
 * Default and customizable Quick Access Toolbar slot registry aligned with `rocx-commands`.
 */
object QatSlotRegistry {
    val DEFAULT_QAT_SLOTS: List<String> = listOf(
        "file.save",
        "edit.undo",
        "edit.redo",
        "file.print",
        "view.chrome_mode",
    )

    val QAT_CUSTOMIZABLE_SLOTS: List<Pair<String, String>> = listOf(
        "file.new" to "New Blank Document",
        "file.startScreen" to "Start Screen",
        "file.open" to "Open",
        "file.save" to "Save",
        "file.saveAs" to "Save As",
        "file.print" to "Print",
        "file.exportPdf" to "Export PDF",
        "edit.undo" to "Undo",
        "edit.redo" to "Redo",
        "edit.cut" to "Cut",
        "edit.copy" to "Copy",
        "edit.paste" to "Paste",
        "edit.find" to "Find",
        "text.bold" to "Bold",
        "text.italic" to "Italic",
        "text.underline" to "Underline",
        "text.clearFormatting" to "Clear Formatting",
        "insert.table" to "Insert Table",
        "comment.new" to "New Comment",
        "view.printPreview" to "Print Preview",
        "view.navigationPane" to "Navigation Pane",
        "view.paragraphMarks" to "Paragraph Marks",
        "view.ribbonCollapsed" to "Collapse Ribbon",
        "view.chrome_mode" to "Switch Ribbon / Classic",
    )

    private val allowedIds: Set<String> = QAT_CUSTOMIZABLE_SLOTS.map { it.first }.toSet()
    private val labelById: Map<String, String> = QAT_CUSTOMIZABLE_SLOTS.toMap()

    fun labelFor(slotId: String): String = labelById[slotId] ?: slotId

    /**
     * Drops unknown or duplicate slot identifiers while preserving caller order.
     */
    fun sanitize(slotIds: List<String>): List<String> {
        val seen = LinkedHashSet<String>()
        for (raw in slotIds) {
            val id = raw.trim()
            if (id in allowedIds) {
                seen.add(id)
            }
        }
        return if (seen.isEmpty()) DEFAULT_QAT_SLOTS else seen.toList()
    }

    /**
     * Toggles [slotId] in [current] while keeping at least one slot present.
     */
    fun toggleSlot(current: List<String>, slotId: String): List<String> {
        if (slotId !in allowedIds) return current
        val sanitized = sanitize(current).toMutableList()
        if (slotId in sanitized) {
            if (sanitized.size > 1) {
                sanitized.remove(slotId)
            }
        } else {
            sanitized.add(slotId)
        }
        return sanitized
    }
}

/**
 * Tablet Quick Access Toolbar rendering projected QAT slots, quick Save/Open/Undo/Redo triggers,
 * a live Ribbon <-> Classic mode toggle button, and a QAT customization menu/dialog.
 */
@Composable
fun QuickAccessBar(
    documentTitle: String?,
    dirty: Boolean,
    chromeMode: ChromeMode,
    qatSlots: List<AndroidChromeSlot>,
    customSlotIds: List<String>,
    isBusy: Boolean,
    onBackToStart: () -> Unit,
    onSlotClick: (AndroidChromeSlot) -> Unit,
    onQuickUndo: () -> Unit,
    onQuickRedo: () -> Unit,
    onQuickSave: () -> Unit,
    onQuickOpen: () -> Unit,
    onToggleChromeMode: () -> Unit,
    onUpdateCustomSlots: (List<String>) -> Unit,
    modifier: Modifier = Modifier,
    compactTitle: Boolean = false,
    darkUi: Boolean = false,
    onToggleDarkUi: ((Boolean) -> Unit)? = null,
) {
    var showCustomizeMenu by remember { mutableStateOf(false) }
    var showCustomizeDialog by remember { mutableStateOf(false) }
    val activeSlotIds = remember(customSlotIds) {
        if (customSlotIds.isEmpty()) QatSlotRegistry.DEFAULT_QAT_SLOTS else customSlotIds
    }

    Surface(
        modifier = modifier.fillMaxWidth(),
        color = MaterialTheme.colorScheme.surface,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            IconButton(
                onClick = onBackToStart,
                enabled = !isBusy,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                    contentDescription = "Back to Start",
                )
            }

            // Projected QAT slots from Rust qatSlotsProjection + fallback quick triggers when needed.
            Row(
                modifier = Modifier.horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                val projectedIds = remember(qatSlots) { qatSlots.map { it.id }.toSet() }

                if ("file.open" !in projectedIds) {
                    IconButton(onClick = onQuickOpen, enabled = !isBusy) {
                        Icon(
                            imageVector = Icons.Outlined.FolderOpen,
                            contentDescription = "Open Document",
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }
                if ("file.save" !in projectedIds) {
                    IconButton(onClick = onQuickSave, enabled = !isBusy) {
                        Icon(
                            imageVector = Icons.Outlined.Save,
                            contentDescription = "Save Document",
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }
                if ("edit.undo" !in projectedIds) {
                    IconButton(onClick = onQuickUndo, enabled = !isBusy) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.Undo,
                            contentDescription = "Undo",
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }
                if ("edit.redo" !in projectedIds) {
                    IconButton(onClick = onQuickRedo, enabled = !isBusy) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.Redo,
                            contentDescription = "Redo",
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }

                qatSlots.forEach { slot ->
                    if (slot.id != "view.chrome_mode") {
                        ChromeSlotButton(
                            slot = slot.copy(enabled = slot.enabled && !isBusy),
                            onClick = { onSlotClick(slot) },
                            iconOnly = true,
                        )
                    }
                }

                Box {
                    IconButton(
                        onClick = { showCustomizeMenu = true },
                        enabled = !isBusy,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Tune,
                            contentDescription = "Customize Quick Access Toolbar",
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    DropdownMenu(
                        expanded = showCustomizeMenu,
                        onDismissRequest = { showCustomizeMenu = false },
                    ) {
                        QatSlotRegistry.DEFAULT_QAT_SLOTS.forEach { slotId ->
                            val isSelected = slotId in activeSlotIds
                            DropdownMenuItem(
                                text = {
                                    AscenderSafeText(
                                        text = QatSlotRegistry.labelFor(slotId),
                                        fontSize = 13.sp,
                                    )
                                },
                                leadingIcon = {
                                    if (isSelected) {
                                        Icon(
                                            imageVector = Icons.Outlined.Check,
                                            contentDescription = null,
                                            modifier = Modifier.size(18.dp),
                                        )
                                    }
                                },
                                onClick = {
                                    onUpdateCustomSlots(
                                        QatSlotRegistry.toggleSlot(activeSlotIds, slotId),
                                    )
                                },
                            )
                        }
                        HorizontalDivider()
                        DropdownMenuItem(
                            text = {
                                AscenderSafeText(
                                    text = "More QAT Commands...",
                                    fontSize = 13.sp,
                                )
                            },
                            onClick = {
                                showCustomizeMenu = false
                                showCustomizeDialog = true
                            },
                        )
                        DropdownMenuItem(
                            text = {
                                AscenderSafeText(
                                    text = "Reset Default QAT",
                                    fontSize = 13.sp,
                                )
                            },
                            onClick = {
                                showCustomizeMenu = false
                                onUpdateCustomSlots(QatSlotRegistry.DEFAULT_QAT_SLOTS)
                            },
                        )
                    }
                }
            }

            val titleText = buildString {
                append(documentTitle?.takeIf { it.isNotBlank() } ?: "Untitled")
                if (dirty) append(" *")
            }
            AscenderSafeText(
                text = titleText,
                fontSize = if (compactTitle) 14.sp else 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp),
            )

            if (onToggleDarkUi != null) {
                IconButton(
                    onClick = { onToggleDarkUi(!darkUi) },
                    enabled = !isBusy,
                ) {
                    Icon(
                        imageVector = if (darkUi) Icons.Outlined.LightMode else Icons.Outlined.DarkMode,
                        contentDescription = if (darkUi) "Light UI" else "Dark UI",
                        modifier = Modifier.size(19.dp),
                    )
                }
            }

            // Live Ribbon <-> Classic chrome mode switch pill.
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = MaterialTheme.colorScheme.secondaryContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            ) {
                TextButton(
                    onClick = onToggleChromeMode,
                    enabled = !isBusy,
                    modifier = Modifier.heightIn(min = 34.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.SwapHoriz,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(modifier = Modifier.width(6.dp))
                    AscenderSafeText(
                        text = if (compactTitle) {
                            chromeMode.label
                        } else {
                            "${chromeMode.label} Mode"
                        },
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                    )
                }
            }
        }
    }

    if (showCustomizeDialog) {
        QatCustomizeDialog(
            selectedIds = activeSlotIds,
            onToggleSlot = { slotId ->
                onUpdateCustomSlots(QatSlotRegistry.toggleSlot(activeSlotIds, slotId))
            },
            onResetDefaults = {
                onUpdateCustomSlots(QatSlotRegistry.DEFAULT_QAT_SLOTS)
            },
            onDismiss = { showCustomizeDialog = false },
        )
    }
}

@Composable
private fun QatCustomizeDialog(
    selectedIds: List<String>,
    onToggleSlot: (String) -> Unit,
    onResetDefaults: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            AscenderSafeText(
                text = "Customize Quick Access Toolbar",
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
            )
        },
        text = {
            Column(modifier = Modifier.fillMaxWidth()) {
                AscenderSafeText(
                    text = "Select actions pinned to the top toolbar:",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(modifier = Modifier.height(8.dp))
                BorderedScrollList(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(300.dp),
                ) {
                    items(
                        items = QatSlotRegistry.QAT_CUSTOMIZABLE_SLOTS,
                        key = { it.first },
                    ) { (slotId, label) ->
                        val checked = slotId in selectedIds
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 8.dp, vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(
                                checked = checked,
                                onCheckedChange = { onToggleSlot(slotId) },
                            )
                            Spacer(modifier = Modifier.width(6.dp))
                            AscenderSafeText(
                                text = label,
                                fontSize = 13.sp,
                                maxLines = 1,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                AscenderSafeText(text = "Done", fontSize = 14.sp)
            }
        },
        dismissButton = {
            OutlinedButton(onClick = onResetDefaults) {
                AscenderSafeText(text = "Reset", fontSize = 13.sp)
            }
        },
    )
}
