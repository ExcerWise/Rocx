package dev.rocx.chrome

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.panes.NavigationHeadingItem
import dev.rocx.panes.SidePaneHost
import dev.rocx.panes.SidePaneKind
import dev.rocx.panes.iconForSidePane
import dev.rocx.ui.AscenderSafeText
import uniffi.rocx_android.AndroidChromeSlot
import uniffi.rocx_android.AndroidClassicMenu
import uniffi.rocx_android.AndroidClassicToolbar
import uniffi.rocx_android.AndroidDocumentSummary
import uniffi.rocx_android.AndroidEditionBadge
import uniffi.rocx_android.AndroidRibbonTab
import kotlin.math.roundToInt

/**
 * Window width breakpoints for adaptive tablet workspace chrome and side-pane docking.
 */
enum class TabletLayoutClass {
    COMPACT_SPLIT,
    TABLET_MEDIUM,
    TABLET_EXPANDED,
}

/**
 * Classifies the current window width in density-independent pixels into [TabletLayoutClass].
 */
fun classifyWindowWidthDp(widthDp: Int): TabletLayoutClass = when {
    widthDp < 600 -> TabletLayoutClass.COMPACT_SPLIT
    widthDp < 840 -> TabletLayoutClass.TABLET_MEDIUM
    else -> TabletLayoutClass.TABLET_EXPANDED
}

/**
 * Full adaptive tablet chrome scaffold combining [QuickAccessBar], [RibbonBar] or
 * [ClassicMenuToolbar], a right-edge side-pane toggle rail, the document viewport [content],
 * a docked [SidePaneHost] (`>= 840dp`) or [ModalBottomSheet] (`< 840dp`), and [StatusBar].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AdaptiveScaffold(
    summary: AndroidDocumentSummary,
    badges: List<AndroidEditionBadge>,
    chromeMode: ChromeMode,
    ribbonTabs: List<AndroidRibbonTab>,
    classicMenus: List<AndroidClassicMenu>,
    classicToolbars: List<AndroidClassicToolbar>,
    qatSlots: List<AndroidChromeSlot>,
    customQatSlotIds: List<String>,
    ribbonCollapsed: Boolean,
    activeSidePane: SidePaneKind?,
    sidePaneSnapshotJson: String,
    isBusy: Boolean,
    onBackToStart: () -> Unit,
    onToggleChromeMode: () -> Unit,
    onToggleRibbonCollapsed: (Boolean) -> Unit,
    onUpdateCustomQatSlots: (List<String>) -> Unit,
    onSlotClick: (AndroidChromeSlot) -> Unit,
    onQuickUndo: () -> Unit,
    onQuickRedo: () -> Unit,
    onQuickSave: () -> Unit,
    onQuickOpen: () -> Unit,
    onSelectSidePane: (SidePaneKind?) -> Unit,
    onRefreshSidePane: () -> Unit,
    onExecuteSidePaneCommand: (commandId: String, paramsJson: String) -> Unit,
    onJumpToHeading: (NavigationHeadingItem) -> Unit,
    onSelectViewMode: (String) -> Unit,
    onToggleDarkCanvas: (Boolean) -> Unit,
    onZoomChange: (Double) -> Unit,
    onZoomSettled: (Double) -> Unit,
    modifier: Modifier = Modifier,
    currentPageNumber: Int = 1,
    darkUi: Boolean = false,
    onToggleDarkUi: ((Boolean) -> Unit)? = null,
    onBadgeClick: (AndroidEditionBadge) -> Unit = {},
    hiddenClassicToolbarIds: Set<String> = emptySet(),
    onToggleClassicToolbarVisibility: (String) -> Unit = {},
    content: @Composable (Modifier) -> Unit,
) {
    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background),
    ) {
        val widthDp = maxWidth.value.roundToInt()
        val layoutClass = classifyWindowWidthDp(widthDp)

        Column(modifier = Modifier.fillMaxSize()) {
            QuickAccessBar(
                documentTitle = summary.displayName,
                dirty = summary.dirty,
                chromeMode = chromeMode,
                qatSlots = qatSlots,
                customSlotIds = customQatSlotIds,
                isBusy = isBusy,
                compactTitle = layoutClass == TabletLayoutClass.COMPACT_SPLIT,
                darkUi = darkUi,
                onToggleDarkUi = onToggleDarkUi,
                onBackToStart = onBackToStart,
                onSlotClick = onSlotClick,
                onQuickUndo = onQuickUndo,
                onQuickRedo = onQuickRedo,
                onQuickSave = onQuickSave,
                onQuickOpen = onQuickOpen,
                onToggleChromeMode = onToggleChromeMode,
                onUpdateCustomSlots = onUpdateCustomQatSlots,
            )

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            when (chromeMode) {
                ChromeMode.RIBBON -> RibbonBar(
                    tabs = ribbonTabs,
                    layoutClass = layoutClass,
                    isBusy = isBusy,
                    collapsed = ribbonCollapsed,
                    onToggleCollapsed = onToggleRibbonCollapsed,
                    onSlotClick = onSlotClick,
                )
                ChromeMode.CLASSIC -> ClassicMenuToolbar(
                    menus = classicMenus,
                    toolbars = classicToolbars,
                    isBusy = isBusy,
                    onSlotClick = onSlotClick,
                    hiddenToolbarIds = hiddenClassicToolbarIds,
                    onToggleToolbarVisibility = onToggleClassicToolbarVisibility,
                )
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            Row(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth(),
            ) {
                content(
                    Modifier
                        .weight(1f)
                        .fillMaxHeight(),
                )

                if (layoutClass == TabletLayoutClass.TABLET_EXPANDED && activeSidePane != null) {
                    VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    SidePaneHost(
                        activePane = activeSidePane,
                        snapshotJson = sidePaneSnapshotJson,
                        isBusy = isBusy,
                        onSelectPane = { next -> onSelectSidePane(next) },
                        onRefreshPane = onRefreshSidePane,
                        onClosePane = { onSelectSidePane(null) },
                        onExecuteCommand = onExecuteSidePaneCommand,
                        onJumpToHeading = onJumpToHeading,
                        modifier = Modifier
                            .width(340.dp)
                            .fillMaxHeight(),
                    )
                }

                VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant)

                SidePaneToggleRail(
                    activeSidePane = activeSidePane,
                    compact = layoutClass == TabletLayoutClass.COMPACT_SPLIT,
                    onTogglePane = { kind ->
                        if (activeSidePane == kind) {
                            onSelectSidePane(null)
                        } else {
                            onSelectSidePane(kind)
                        }
                    },
                    modifier = Modifier.fillMaxHeight(),
                )
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            StatusBar(
                summary = summary,
                badges = badges,
                layoutClass = layoutClass,
                isBusy = isBusy,
                onSelectViewMode = onSelectViewMode,
                onToggleDarkCanvas = onToggleDarkCanvas,
                onZoomChange = onZoomChange,
                onZoomSettled = onZoomSettled,
                currentPageNumber = currentPageNumber,
                onBadgeClick = onBadgeClick,
            )
        }

        if (layoutClass != TabletLayoutClass.TABLET_EXPANDED && activeSidePane != null) {
            val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
            ModalBottomSheet(
                onDismissRequest = { onSelectSidePane(null) },
                sheetState = sheetState,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 320.dp, max = 560.dp),
                ) {
                    SidePaneHost(
                        activePane = activeSidePane,
                        snapshotJson = sidePaneSnapshotJson,
                        isBusy = isBusy,
                        onSelectPane = { next -> onSelectSidePane(next) },
                        onRefreshPane = onRefreshSidePane,
                        onClosePane = { onSelectSidePane(null) },
                        onExecuteCommand = onExecuteSidePaneCommand,
                        onJumpToHeading = onJumpToHeading,
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
        }
    }
}

/**
 * Compact vertical icon rail allowing one-tap toggling of any of the 8 side panes.
 */
@Composable
private fun SidePaneToggleRail(
    activeSidePane: SidePaneKind?,
    compact: Boolean,
    onTogglePane: (SidePaneKind) -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier.width(if (compact) 46.dp else 64.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(vertical = 6.dp, horizontal = 4.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            SidePaneKind.entries.forEach { kind ->
                val selected = kind == activeSidePane
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(
                            if (selected) {
                                MaterialTheme.colorScheme.primaryContainer
                            } else {
                                androidx.compose.ui.graphics.Color.Transparent
                            },
                        )
                        .clickable { onTogglePane(kind) }
                        .padding(vertical = 6.dp, horizontal = 2.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Icon(
                        imageVector = iconForSidePane(kind),
                        contentDescription = kind.title,
                        tint = if (selected) {
                            MaterialTheme.colorScheme.onPrimaryContainer
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                        modifier = Modifier.size(19.dp),
                    )
                    if (!compact) {
                        AscenderSafeText(
                            text = kind.shortLabel,
                            fontSize = 9.sp,
                            color = if (selected) {
                                MaterialTheme.colorScheme.onPrimaryContainer
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}
