package dev.rocx.chrome

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.LightMode
import androidx.compose.material.icons.outlined.ZoomIn
import androidx.compose.material.icons.outlined.ZoomOut
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.canvas.DocumentViewportLayout
import dev.rocx.ui.AscenderSafeText
import uniffi.rocx_android.AndroidDocumentSummary
import uniffi.rocx_android.AndroidEditionBadge
import kotlin.math.roundToInt

/**
 * View-mode options matching `crates/rocx-android-ffi/src/document.rs`.
 */
enum class StatusViewMode(val id: String, val label: String, val shortLabel: String) {
    PrintLayout("print_layout", "Print Layout", "Print"),
    WebLayout("web_layout", "Web Layout", "Web"),
    ReadMode("read_mode", "Read Mode", "Read"),
    Draft("draft", "Draft", "Draft"),
    Outline("outline", "Outline", "Outline"),
    PrintPreview("print_preview", "Print Preview", "Preview"),
    ;

    companion object {
        fun fromId(id: String): StatusViewMode =
            entries.firstOrNull { it.id == id } ?: PrintLayout
    }
}

/**
 * Adaptive tablet status bar showing page/word/char counts, dirty/lossy indicators,
 * view-mode pills, Dark Canvas toggle, zoom controls, and edition badge chips.
 */
@Composable
fun StatusBar(
    summary: AndroidDocumentSummary,
    badges: List<AndroidEditionBadge>,
    layoutClass: TabletLayoutClass,
    isBusy: Boolean,
    onSelectViewMode: (String) -> Unit,
    onToggleDarkCanvas: (Boolean) -> Unit,
    onZoomChange: (Double) -> Unit,
    onZoomSettled: (Double) -> Unit,
    modifier: Modifier = Modifier,
    currentPageNumber: Int = 1,
    onBadgeClick: (AndroidEditionBadge) -> Unit = {},
) {
    val activeMode = StatusViewMode.fromId(summary.viewMode)
    val totalPages = summary.pageCount.toInt().coerceAtLeast(1)
    val safePage = currentPageNumber.coerceIn(1, totalPages)
    var showViewMenu by remember { mutableStateOf(false) }

    Surface(
        modifier = modifier.fillMaxWidth(),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            StatusMetaChip(text = "Page $safePage of $totalPages")
            StatusMetaChip(text = "${summary.wordCount} words")
            if (layoutClass != TabletLayoutClass.COMPACT_SPLIT) {
                StatusMetaChip(text = "${summary.charCount} chars")
                StatusMetaChip(text = summary.formatId.uppercase())
            }

            if (summary.dirty) {
                StatusMetaChip(text = "Unsaved", highlight = true)
            }
            if (summary.lossy) {
                StatusMetaChip(text = "Lossy Import", highlight = true)
            }

            badges.forEach { badge ->
                StatusMetaChip(
                    text = badge.label,
                    onClick = if (badge.actionId != null) {
                        { onBadgeClick(badge) }
                    } else {
                        null
                    },
                )
            }

            Spacer(modifier = Modifier.width(6.dp))

            if (layoutClass == TabletLayoutClass.COMPACT_SPLIT) {
                Box {
                    Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = MaterialTheme.colorScheme.surface,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    ) {
                        TextButton(
                            onClick = { showViewMenu = true },
                            enabled = !isBusy,
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                            modifier = Modifier.heightIn(min = 30.dp),
                        ) {
                            AscenderSafeText(
                                text = activeMode.label,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Medium,
                            )
                            Spacer(modifier = Modifier.width(4.dp))
                            Icon(
                                imageVector = Icons.Outlined.ExpandMore,
                                contentDescription = null,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                    }
                    DropdownMenu(
                        expanded = showViewMenu,
                        onDismissRequest = { showViewMenu = false },
                    ) {
                        StatusViewMode.entries.forEach { mode ->
                            DropdownMenuItem(
                                text = {
                                    val prefix = if (mode == activeMode) "* " else ""
                                    AscenderSafeText(text = "$prefix${mode.label}", fontSize = 13.sp)
                                },
                                onClick = {
                                    showViewMenu = false
                                    onSelectViewMode(mode.id)
                                },
                            )
                        }
                    }
                }
            } else {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    StatusViewMode.entries.forEach { mode ->
                        val selected = mode == activeMode
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = if (selected) {
                                MaterialTheme.colorScheme.primaryContainer
                            } else {
                                MaterialTheme.colorScheme.surface
                            },
                            border = BorderStroke(
                                1.dp,
                                if (selected) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.outlineVariant
                                },
                            ),
                            modifier = Modifier.clickable(enabled = !isBusy) {
                                onSelectViewMode(mode.id)
                            },
                        ) {
                            AscenderSafeText(
                                text = if (layoutClass == TabletLayoutClass.TABLET_EXPANDED) {
                                    mode.label
                                } else {
                                    mode.shortLabel
                                },
                                fontSize = 11.sp,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                color = if (selected) {
                                    MaterialTheme.colorScheme.onPrimaryContainer
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                            )
                        }
                    }
                }
            }

            IconButton(
                onClick = { onToggleDarkCanvas(!summary.darkCanvas) },
                enabled = !isBusy,
                modifier = Modifier.size(32.dp),
            ) {
                Icon(
                    imageVector = if (summary.darkCanvas) {
                        Icons.Outlined.LightMode
                    } else {
                        Icons.Outlined.DarkMode
                    },
                    contentDescription = if (summary.darkCanvas) "Light Canvas" else "Dark Canvas",
                    modifier = Modifier.size(18.dp),
                )
            }

            StatusZoomControls(
                zoom = summary.zoom,
                enabled = !isBusy,
                onZoomChange = onZoomChange,
                onZoomSettled = onZoomSettled,
            )
        }
    }
}

@Composable
private fun StatusZoomControls(
    zoom: Double,
    enabled: Boolean,
    onZoomChange: (Double) -> Unit,
    onZoomSettled: (Double) -> Unit,
) {
    val zoomPct = (zoom * 100.0).roundToInt()
    Row(verticalAlignment = Alignment.CenterVertically) {
        IconButton(
            onClick = {
                val next = (zoom - 0.15).coerceIn(
                    DocumentViewportLayout.MIN_ZOOM,
                    DocumentViewportLayout.MAX_ZOOM,
                )
                onZoomChange(next)
                onZoomSettled(next)
            },
            enabled = enabled && zoom > DocumentViewportLayout.MIN_ZOOM,
            modifier = Modifier.size(30.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.ZoomOut,
                contentDescription = "Zoom out",
                modifier = Modifier.size(17.dp),
            )
        }
        TextButton(
            onClick = {
                onZoomChange(1.0)
                onZoomSettled(1.0)
            },
            enabled = enabled,
            contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp),
            modifier = Modifier.heightIn(min = 28.dp),
        ) {
            AscenderSafeText(
                text = "$zoomPct%",
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
            )
        }
        IconButton(
            onClick = {
                val next = (zoom + 0.15).coerceIn(
                    DocumentViewportLayout.MIN_ZOOM,
                    DocumentViewportLayout.MAX_ZOOM,
                )
                onZoomChange(next)
                onZoomSettled(next)
            },
            enabled = enabled && zoom < DocumentViewportLayout.MAX_ZOOM,
            modifier = Modifier.size(30.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.ZoomIn,
                contentDescription = "Zoom in",
                modifier = Modifier.size(17.dp),
            )
        }
    }
}

@Composable
private fun StatusMetaChip(
    text: String,
    highlight: Boolean = false,
    onClick: (() -> Unit)? = null,
) {
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = if (highlight) {
            MaterialTheme.colorScheme.tertiaryContainer
        } else {
            MaterialTheme.colorScheme.surface
        },
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier,
    ) {
        AscenderSafeText(
            text = text,
            fontSize = 11.sp,
            fontWeight = if (highlight) FontWeight.SemiBold else FontWeight.Medium,
            color = if (highlight) {
                MaterialTheme.colorScheme.onTertiaryContainer
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
        )
    }
}
