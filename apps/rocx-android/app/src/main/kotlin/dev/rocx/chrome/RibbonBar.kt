package dev.rocx.chrome

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.PrimaryScrollableTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import dev.rocx.ui.ChromeSlotButton
import uniffi.rocx_android.AndroidChromeSlot
import uniffi.rocx_android.AndroidRibbonGroup
import uniffi.rocx_android.AndroidRibbonTab

/**
 * High-level dispatch target for a clicked [AndroidChromeSlot].
 */
enum class SlotRouteTarget {
    COMMAND,
    DIALOG,
    FILE_PICKER,
    APP_ACTION,
}

/**
 * Maps `slot.dispatchKind` (and special shell slots like `view.chrome_mode`) to a [SlotRouteTarget]
 * so callers route modal dialogs, SAF file pickers, and app-level mode actions separately from
 * `executeSlotAction`.
 */
fun classifySlotDispatch(slot: AndroidChromeSlot): SlotRouteTarget {
    if (slot.id == "view.chrome_mode") {
        return SlotRouteTarget.APP_ACTION
    }
    return when (slot.dispatchKind.trim().lowercase()) {
        "dialog" -> SlotRouteTarget.DIALOG
        "file_picker", "load", "save", "export" -> SlotRouteTarget.FILE_PICKER
        "app_action", "mode_toggle" -> SlotRouteTarget.APP_ACTION
        else -> SlotRouteTarget.COMMAND
    }
}

/**
 * Adaptive Modern Ribbon bar rendering visible [AndroidRibbonTab]s (including contextual
 * Table/Picture/HeaderFooter/Equation/Shape tabs), horizontal scrollable [AndroidRibbonGroup]s
 * on expanded tablets (`>= 840dp`), and a collapsible compact single-row strip on narrower windows.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RibbonBar(
    tabs: List<AndroidRibbonTab>,
    layoutClass: TabletLayoutClass,
    isBusy: Boolean,
    collapsed: Boolean,
    onToggleCollapsed: (Boolean) -> Unit,
    onSlotClick: (AndroidChromeSlot) -> Unit,
    modifier: Modifier = Modifier,
) {
    val visibleTabs = remember(tabs) { tabs.filter { it.visible } }
    var selectedTabId by remember { mutableStateOf(visibleTabs.firstOrNull()?.id ?: "home") }

    // Keep selectedTabId valid when contextual tabs appear/disappear.
    LaunchedEffect(visibleTabs) {
        if (visibleTabs.none { it.id == selectedTabId }) {
            selectedTabId = visibleTabs.firstOrNull()?.id ?: "home"
        }
    }

    val selectedIndex = visibleTabs.indexOfFirst { it.id == selectedTabId }.coerceAtLeast(0)
    val activeTab = visibleTabs.getOrNull(selectedIndex)

    Surface(
        modifier = modifier.fillMaxWidth(),
        color = MaterialTheme.colorScheme.surface,
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (visibleTabs.isNotEmpty()) {
                    PrimaryScrollableTabRow(
                        selectedTabIndex = selectedIndex,
                        modifier = Modifier.weight(1f),
                        edgePadding = 8.dp,
                        containerColor = MaterialTheme.colorScheme.surface,
                        divider = {},
                    ) {
                        visibleTabs.forEachIndexed { index, tab ->
                            val isSelected = index == selectedIndex
                            Tab(
                                selected = isSelected,
                                onClick = {
                                    selectedTabId = tab.id
                                    if (collapsed) {
                                        onToggleCollapsed(false)
                                    }
                                },
                                text = {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        if (tab.contextual) {
                                            Surface(
                                                shape = RoundedCornerShape(4.dp),
                                                color = MaterialTheme.colorScheme.tertiaryContainer,
                                            ) {
                                                AscenderSafeText(
                                                    text = "Context",
                                                    fontSize = 10.sp,
                                                    fontWeight = FontWeight.SemiBold,
                                                    color = MaterialTheme.colorScheme.onTertiaryContainer,
                                                    modifier = Modifier.padding(horizontal = 4.dp, vertical = 1.dp),
                                                )
                                            }
                                        }
                                        AscenderSafeText(
                                            text = tab.label,
                                            fontSize = 13.sp,
                                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                            color = if (tab.contextual) {
                                                MaterialTheme.colorScheme.tertiary
                                            } else if (isSelected) {
                                                MaterialTheme.colorScheme.primary
                                            } else {
                                                MaterialTheme.colorScheme.onSurfaceVariant
                                            },
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                },
                            )
                        }
                    }
                } else {
                    Spacer(modifier = Modifier.weight(1f))
                }

                IconButton(
                    onClick = { onToggleCollapsed(!collapsed) },
                    enabled = !isBusy,
                ) {
                    Icon(
                        imageVector = if (collapsed) {
                            Icons.Outlined.ExpandMore
                        } else {
                            Icons.Outlined.ExpandLess
                        },
                        contentDescription = if (collapsed) "Expand Ribbon" else "Collapse Ribbon",
                        modifier = Modifier.size(20.dp),
                    )
                }
            }

            if (!collapsed && activeTab != null) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))
                if (layoutClass == TabletLayoutClass.TABLET_EXPANDED) {
                    ExpandedRibbonGroupsRow(
                        groups = activeTab.groups,
                        isBusy = isBusy,
                        onSlotClick = onSlotClick,
                    )
                } else {
                    CompactRibbonSlotsRow(
                        groups = activeTab.groups,
                        isBusy = isBusy,
                        onSlotClick = onSlotClick,
                    )
                }
            }
        }
    }
}

@Composable
private fun ExpandedRibbonGroupsRow(
    groups: List<AndroidRibbonGroup>,
    isBusy: Boolean,
    onSlotClick: (AndroidChromeSlot) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 10.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.Top,
    ) {
        groups.forEach { group ->
            RibbonGroupCard(
                group = group,
                isBusy = isBusy,
                onSlotClick = onSlotClick,
            )
        }
    }
}

@Composable
private fun RibbonGroupCard(
    group: AndroidRibbonGroup,
    isBusy: Boolean,
    onSlotClick: (AndroidChromeSlot) -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f)),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                group.slots.forEach { slot ->
                    ChromeSlotButton(
                        slot = slot.copy(enabled = slot.enabled && !isBusy),
                        onClick = { onSlotClick(slot) },
                        showLabel = true,
                    )
                }
            }
            Spacer(modifier = Modifier.height(4.dp))
            AscenderSafeText(
                text = group.label,
                fontSize = 11.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun CompactRibbonSlotsRow(
    groups: List<AndroidRibbonGroup>,
    isBusy: Boolean,
    onSlotClick: (AndroidChromeSlot) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 8.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        groups.forEachIndexed { groupIndex, group ->
            if (groupIndex > 0) {
                Spacer(modifier = Modifier.width(4.dp))
                Surface(
                    color = MaterialTheme.colorScheme.outlineVariant,
                    modifier = Modifier
                        .width(1.dp)
                        .height(24.dp),
                ) {}
                Spacer(modifier = Modifier.width(4.dp))
            }
            group.slots.forEach { slot ->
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
