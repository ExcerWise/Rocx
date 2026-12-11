package dev.rocx.chrome

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.ui.AscenderSafeText
import dev.rocx.ui.ChromeSlotButton
import dev.rocx.ui.iconForChromeSlot
import uniffi.rocx_android.AndroidChromeSlot
import uniffi.rocx_android.AndroidClassicMenu
import uniffi.rocx_android.AndroidClassicToolbar

/**
 * Classic Menu Bar + toggleable Classic Toolbars (`Standard`, `Formatting`, etc.) projected from
 * Rust `classicMenusProjection()` and `classicToolbarsProjection()`.
 */
@Composable
fun ClassicMenuToolbar(
    menus: List<AndroidClassicMenu>,
    toolbars: List<AndroidClassicToolbar>,
    isBusy: Boolean,
    onSlotClick: (AndroidChromeSlot) -> Unit,
    modifier: Modifier = Modifier,
) {
    var openMenuId by remember { mutableStateOf<String?>(null) }
    var showToolbarVisibilityMenu by remember { mutableStateOf(false) }
    val hiddenToolbarIds = remember { mutableStateMapOf<String, Boolean>() }

    Surface(
        modifier = modifier.fillMaxWidth(),
        color = MaterialTheme.colorScheme.surface,
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            // Classic Menu Bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 8.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                menus.forEach { menu ->
                    Box {
                        TextButton(
                            onClick = { openMenuId = menu.id },
                            enabled = !isBusy,
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                            modifier = Modifier.heightIn(min = 34.dp),
                        ) {
                            AscenderSafeText(
                                text = menu.label,
                                fontSize = 13.sp,
                                fontWeight = FontWeight.Medium,
                            )
                        }

                        DropdownMenu(
                            expanded = openMenuId == menu.id,
                            onDismissRequest = { openMenuId = null },
                        ) {
                            menu.items.forEach { entry ->
                                if (entry.isSeparator) {
                                    HorizontalDivider(
                                        modifier = Modifier.padding(vertical = 2.dp),
                                        color = MaterialTheme.colorScheme.outlineVariant,
                                    )
                                } else {
                                    val slot = entry.slot
                                    if (slot != null) {
                                        DropdownMenuItem(
                                            enabled = slot.enabled && !isBusy,
                                            text = {
                                                Row(
                                                    verticalAlignment = Alignment.CenterVertically,
                                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                                ) {
                                                    AscenderSafeText(
                                                        text = slot.label,
                                                        fontSize = 13.sp,
                                                        modifier = Modifier.weight(1f, fill = false),
                                                    )
                                                    val shortcut = slot.shortcut
                                                    if (!shortcut.isNullOrBlank()) {
                                                        AscenderSafeText(
                                                            text = shortcut,
                                                            fontSize = 11.sp,
                                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                        )
                                                    }
                                                }
                                            },
                                            leadingIcon = {
                                                Icon(
                                                    imageVector = iconForChromeSlot(slot.id),
                                                    contentDescription = null,
                                                    modifier = Modifier.size(18.dp),
                                                )
                                            },
                                            trailingIcon = if (slot.checked) {
                                                {
                                                    Icon(
                                                        imageVector = Icons.Outlined.Check,
                                                        contentDescription = "Active",
                                                        tint = MaterialTheme.colorScheme.primary,
                                                        modifier = Modifier.size(16.dp),
                                                    )
                                                }
                                            } else {
                                                null
                                            },
                                            onClick = {
                                                openMenuId = null
                                                onSlotClick(slot)
                                            },
                                        )
                                    }
                                }
                            }
                        }
                    }
                }

                Spacer(modifier = Modifier.width(8.dp))

                if (toolbars.isNotEmpty()) {
                    Box {
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        ) {
                            TextButton(
                                onClick = { showToolbarVisibilityMenu = true },
                                enabled = !isBusy,
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                                modifier = Modifier.heightIn(min = 30.dp),
                            ) {
                                AscenderSafeText(
                                    text = "Toolbars",
                                    fontSize = 12.sp,
                                )
                                Spacer(modifier = Modifier.width(4.dp))
                                Icon(
                                    imageVector = Icons.Outlined.ExpandMore,
                                    contentDescription = null,
                                    modifier = Modifier.size(15.dp),
                                )
                            }
                        }

                        DropdownMenu(
                            expanded = showToolbarVisibilityMenu,
                            onDismissRequest = { showToolbarVisibilityMenu = false },
                        ) {
                            toolbars.forEach { toolbar ->
                                val visible = hiddenToolbarIds[toolbar.id] != true
                                DropdownMenuItem(
                                    text = {
                                        AscenderSafeText(
                                            text = toolbar.label,
                                            fontSize = 13.sp,
                                        )
                                    },
                                    leadingIcon = {
                                        if (visible) {
                                            Icon(
                                                imageVector = Icons.Outlined.Check,
                                                contentDescription = null,
                                                modifier = Modifier.size(16.dp),
                                            )
                                        }
                                    },
                                    onClick = {
                                        hiddenToolbarIds[toolbar.id] = visible
                                    },
                                )
                            }
                        }
                    }
                }
            }

            // Visible Classic Toolbars
            toolbars.forEach { toolbar ->
                val visible = hiddenToolbarIds[toolbar.id] != true
                if (visible) {
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState())
                            .padding(horizontal = 10.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        AscenderSafeText(
                            text = "${toolbar.label}:",
                            fontSize = 11.sp,
                            fontWeight = FontWeight.Medium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(end = 4.dp),
                        )
                        toolbar.slots.forEach { slot ->
                            ChromeSlotButton(
                                slot = slot.copy(enabled = slot.enabled && !isBusy),
                                onClick = { onSlotClick(slot) },
                                showLabel = false,
                                iconOnly = true,
                            )
                        }
                    }
                }
            }
        }
    }
}
