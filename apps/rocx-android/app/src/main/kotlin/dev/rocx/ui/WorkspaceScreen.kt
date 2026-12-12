package dev.rocx.ui

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import dev.rocx.a11y.A11yTreeParser
import dev.rocx.a11y.A11yVirtualNode
import dev.rocx.a11y.DocumentAccessibilityDelegate
import dev.rocx.canvas.DocumentViewport
import dev.rocx.canvas.TileManager
import dev.rocx.canvas.rememberDocumentViewportState
import dev.rocx.chrome.AdaptiveScaffold
import dev.rocx.chrome.ChromeMode
import dev.rocx.dialogs.ActiveTabletDialog
import dev.rocx.dialogs.DialogHost
import dev.rocx.dialogs.DialogHostCallbacks
import dev.rocx.dialogs.DialogHostState
import dev.rocx.dialogs.DialogSlotRouter
import dev.rocx.dialogs.JsonPayloadBuilder
import dev.rocx.input.AndroidClipboardBridge
import dev.rocx.input.ClipboardModeHelper
import dev.rocx.input.ContextMenuSnapshot
import dev.rocx.input.DocumentEditableView
import dev.rocx.input.DocumentInputListener
import dev.rocx.input.SelectionOverlay
import dev.rocx.panes.SidePaneKind
import dev.rocx.pro.EditionIntegration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidChromeSlot
import uniffi.rocx_android.AndroidClassicMenu
import uniffi.rocx_android.AndroidClassicToolbar
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidDocumentSummary
import uniffi.rocx_android.AndroidEditionBadge
import uniffi.rocx_android.AndroidEditionLicensePrompt
import uniffi.rocx_android.AndroidPageMetrics
import uniffi.rocx_android.AndroidRibbonTab
import uniffi.rocx_android.AndroidSelectionState

/**
 * Available document view modes matching `crates/rocx-android-ffi/src/document.rs`.
 */
enum class ViewModeOption(val id: String, val label: String) {
    PrintLayout("print_layout", "Print Layout"),
    WebLayout("web_layout", "Web Layout"),
    ReadMode("read_mode", "Read Mode"),
    Draft("draft", "Draft"),
    Outline("outline", "Outline"),
    PrintPreview("print_preview", "Print Preview"),
    ;

    companion object {
        fun fromId(id: String): ViewModeOption =
            entries.firstOrNull { it.id == id } ?: PrintLayout
    }
}

/**
 * Supported export formats exposed in the tablet action bar and Ribbon/Classic menus.
 */
enum class ExportFormatOption(val formatId: String, val label: String) {
    Pdf("pdf", "Export PDF (.pdf)"),
    Docx("docx", "Export Word (.docx)"),
    Markdown("markdown", "Export Markdown (.md)"),
    Odt("odt", "Export OpenDocument (.odt)"),
    Hwpx("hwpx", "Export HWPX (.hwpx)"),
}

/**
 * High-level workspace action resolved from Ribbon/Classic/QAT slot clicks, hardware keyboard
 * UI shortcuts, or status-bar badge clicks.
 */
sealed interface WorkspaceUiAction {
    data object NewBlankDocument : WorkspaceUiAction
    data object BackToStart : WorkspaceUiAction
    data object NewWindow : WorkspaceUiAction
    data object OpenDocumentPicker : WorkspaceUiAction
    data object SaveDocument : WorkspaceUiAction
    data object SaveAsDocument : WorkspaceUiAction
    data class ExportDocument(val format: ExportFormatOption) : WorkspaceUiAction
    data object PrintDocument : WorkspaceUiAction
    data object ToggleChromeMode : WorkspaceUiAction
    data class ToggleDarkCanvas(val enabled: Boolean) : WorkspaceUiAction
    data class ToggleDarkUi(val enabled: Boolean) : WorkspaceUiAction
    data class ToggleRibbonCollapsed(val collapsed: Boolean) : WorkspaceUiAction
    data class SelectViewMode(val mode: ViewModeOption) : WorkspaceUiAction
    data class SetSidePane(val pane: SidePaneKind?) : WorkspaceUiAction
    data object ClipboardCut : WorkspaceUiAction
    data object ClipboardCopy : WorkspaceUiAction
    data class ClipboardPaste(val pasteMode: String) : WorkspaceUiAction
    data object LaunchPhotoPicker : WorkspaceUiAction
    data class OpenDialog(val dialog: ActiveTabletDialog) : WorkspaceUiAction
    data object CancelIme : WorkspaceUiAction
    data object ShowKeytipsHint : WorkspaceUiAction
    data class ExecuteSlot(val slotId: String) : WorkspaceUiAction
}

/**
 * Pure Kotlin router mapping chrome slot identifiers, hardware-key `ui.*` actions, and
 * status-bar badge actions into typed [WorkspaceUiAction] targets.
 */
object WorkspaceActionRouter {
    fun routeSlotClick(
        slotId: String,
        activeSidePane: SidePaneKind?,
        ribbonCollapsed: Boolean,
        darkCanvas: Boolean,
        darkUi: Boolean,
    ): WorkspaceUiAction {
        val id = slotId.trim()
        return when (id) {
            "file.new" -> WorkspaceUiAction.NewBlankDocument
            "file.startScreen" -> WorkspaceUiAction.BackToStart
            "file.newWindow" -> WorkspaceUiAction.NewWindow
            "file.open" -> WorkspaceUiAction.OpenDocumentPicker
            "file.save" -> WorkspaceUiAction.SaveDocument
            "file.saveAs" -> WorkspaceUiAction.SaveAsDocument
            "file.print" -> WorkspaceUiAction.PrintDocument
            "file.exportPdf" -> WorkspaceUiAction.ExportDocument(ExportFormatOption.Pdf)
            "file.exportDocx" -> WorkspaceUiAction.ExportDocument(ExportFormatOption.Docx)
            "file.exportMarkdown" -> WorkspaceUiAction.ExportDocument(ExportFormatOption.Markdown)
            "file.exportOdt" -> WorkspaceUiAction.ExportDocument(ExportFormatOption.Odt)
            "file.exportHwpx" -> WorkspaceUiAction.ExportDocument(ExportFormatOption.Hwpx)
            "view.chrome_mode" -> WorkspaceUiAction.ToggleChromeMode
            "view.darkCanvas" -> WorkspaceUiAction.ToggleDarkCanvas(!darkCanvas)
            "view.darkUi", "app.theme" -> WorkspaceUiAction.ToggleDarkUi(!darkUi)
            "view.ribbonCollapsed" -> WorkspaceUiAction.ToggleRibbonCollapsed(!ribbonCollapsed)
            "view.printLayout" -> WorkspaceUiAction.SelectViewMode(ViewModeOption.PrintLayout)
            "view.webLayout" -> WorkspaceUiAction.SelectViewMode(ViewModeOption.WebLayout)
            "view.readMode" -> WorkspaceUiAction.SelectViewMode(ViewModeOption.ReadMode)
            "view.draftView" -> WorkspaceUiAction.SelectViewMode(ViewModeOption.Draft)
            "view.outlineView" -> WorkspaceUiAction.SelectViewMode(ViewModeOption.Outline)
            "view.printPreview" -> WorkspaceUiAction.SelectViewMode(ViewModeOption.PrintPreview)
            "view.navigationPane" -> togglePane(SidePaneKind.NAVIGATION, activeSidePane)
            "styles.pane", "view.stylesPane" -> togglePane(SidePaneKind.STYLES, activeSidePane)
            "styles.inspector" -> togglePane(SidePaneKind.STYLE_INSPECTOR, activeSidePane)
            "review.commentsPane", "comment.pane" -> togglePane(SidePaneKind.COMMENTS, activeSidePane)
            "review.reviewingPane" -> togglePane(SidePaneKind.REVIEWING, activeSidePane)
            "version.history" -> togglePane(SidePaneKind.VERSION_HISTORY, activeSidePane)
            "image.settingsPane" -> togglePane(SidePaneKind.IMAGE_SETTINGS, activeSidePane)
            "table.settingsPane" -> togglePane(SidePaneKind.TABLE_SETTINGS, activeSidePane)
            "edit.cut" -> WorkspaceUiAction.ClipboardCut
            "edit.copy" -> WorkspaceUiAction.ClipboardCopy
            "edit.paste" -> WorkspaceUiAction.ClipboardPaste(ClipboardModeHelper.DEFAULT)
            "edit.pastePlain" -> WorkspaceUiAction.ClipboardPaste(ClipboardModeHelper.PLAIN_TEXT)
            "insert.image" -> WorkspaceUiAction.LaunchPhotoPicker
            "help.about" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.About)
            else -> {
                val dialog = DialogSlotRouter.dialogForSlotId(id)
                if (dialog != null) {
                    WorkspaceUiAction.OpenDialog(dialog)
                } else {
                    WorkspaceUiAction.ExecuteSlot(id)
                }
            }
        }
    }

    fun routeUiAction(actionId: String): WorkspaceUiAction? {
        val trimmed = actionId.trim()
        return when (trimmed) {
            "ui.openFind" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.FindReplace(replaceMode = false))
            "ui.openReplace" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.FindReplace(replaceMode = true))
            "ui.openGoTo" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.GoTo)
            "ui.openSettings" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.Settings)
            "ui.openHyperlink" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.Hyperlink)
            "ui.openBookmark" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.Bookmark)
            "ui.openFile" -> WorkspaceUiAction.OpenDocumentPicker
            "ui.openSaveAs" -> WorkspaceUiAction.SaveAsDocument
            "ui.openPrint" -> WorkspaceUiAction.PrintDocument
            "ui.openAbout", "help.about" -> WorkspaceUiAction.OpenDialog(ActiveTabletDialog.About)
            "ime.cancel" -> WorkspaceUiAction.CancelIme
            "alt.keytips" -> WorkspaceUiAction.ShowKeytipsHint
            else -> DialogSlotRouter.dialogForSlotId(trimmed)?.let { WorkspaceUiAction.OpenDialog(it) }
        }
    }

    fun routeBadgeAction(actionId: String?): WorkspaceUiAction? {
        val trimmed = actionId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return routeUiAction(trimmed)
            ?: SidePaneKind.fromPaneId(trimmed)?.let { WorkspaceUiAction.SetSidePane(it) }
            ?: DialogSlotRouter.dialogForSlotId(trimmed)?.let { WorkspaceUiAction.OpenDialog(it) }
    }

    fun computeActiveFloatingFormats(ribbonTabs: List<AndroidRibbonTab>): Set<String> {
        val active = HashSet<String>(3)
        val targets = setOf("text.bold", "text.italic", "text.underline")
        for (tab in ribbonTabs) {
            for (group in tab.groups) {
                for (slot in group.slots) {
                    if (slot.id in targets && slot.checked) {
                        active.add(slot.id)
                    }
                }
            }
        }
        return active
    }

    private fun togglePane(target: SidePaneKind, current: SidePaneKind?): WorkspaceUiAction.SetSidePane =
        WorkspaceUiAction.SetSidePane(if (current == target) null else target)
}

/**
 * Full Phase 2 adaptive tablet workspace combining [AdaptiveScaffold] (QuickAccessBar, Ribbon or
 * Classic Menus/Toolbars, right-edge SidePane rail, docked/modal 8-pane [SidePaneHost], StatusBar),
 * [DocumentViewport] with [DocumentEditableView] (IME, handwriting, hardware keyboard, drop) and
 * [SelectionOverlay] (caret, selection highlights, teardrop handles, floating pill, context menu),
 * TalkBack [DocumentAccessibilityDelegate], and [DialogHost].
 */
@Composable
fun WorkspaceScreen(
    doc: AndroidDocumentHandle,
    summary: AndroidDocumentSummary,
    pages: List<AndroidPageMetrics>,
    badges: List<AndroidEditionBadge>,
    tileManager: TileManager,
    selectionState: AndroidSelectionState?,
    chromeMode: ChromeMode,
    ribbonTabs: List<AndroidRibbonTab>,
    classicMenus: List<AndroidClassicMenu>,
    classicToolbars: List<AndroidClassicToolbar>,
    qatSlots: List<AndroidChromeSlot>,
    customQatSlotIds: List<String>,
    ribbonCollapsed: Boolean,
    activeSidePane: SidePaneKind?,
    sidePaneSnapshotJson: String,
    spreadMode: Boolean,
    darkUi: Boolean,
    isBusy: Boolean,
    activeDialog: ActiveTabletDialog?,
    dialogHostState: DialogHostState,
    dialogHostCallbacks: DialogHostCallbacks,
    clipboardBridge: AndroidClipboardBridge,
    documentMutationTick: Long,
    contextMenuSnapshot: ContextMenuSnapshot?,
    contextMenuAnchorPx: Offset?,
    onBackToStart: () -> Unit,
    onNewBlankDocument: () -> Unit,
    onNewWindow: () -> Unit,
    onOpenDocument: () -> Unit,
    onSave: () -> Unit,
    onSaveAs: () -> Unit,
    onExport: (ExportFormatOption) -> Unit,
    onPrint: () -> Unit,
    onSelectViewMode: (ViewModeOption) -> Unit,
    onZoomChange: (Double) -> Unit,
    onZoomSettled: (Double) -> Unit,
    onToggleDarkCanvas: (Boolean) -> Unit,
    onToggleDarkUi: (Boolean) -> Unit,
    onToggleChromeMode: () -> Unit,
    onToggleRibbonCollapsed: (Boolean) -> Unit,
    onUpdateCustomQatSlots: (List<String>) -> Unit,
    onSelectSidePane: (SidePaneKind?) -> Unit,
    onRefreshSidePane: () -> Unit,
    onOpenDialog: (ActiveTabletDialog) -> Unit,
    onDismissDialog: () -> Unit,
    onLaunchPhotoPicker: () -> Unit,
    onWebViewportWidthPtChanged: (Double) -> Unit,
    onTapPage: (pageIndex: Int, xPt: Double, yPt: Double, tapCount: Int, extendSelection: Boolean) -> Unit,
    onDragSelectionHandle: (isStartHandle: Boolean, pageIndex: Int, xPt: Double, yPt: Double) -> Unit,
    onDragSelectionHandleFinished: () -> Unit,
    onContextMenuRequest: (pageIndex: Int, xPt: Double, yPt: Double, screenAnchorPx: Offset) -> Unit,
    onDismissContextMenu: () -> Unit,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    onExecuteSlotAction: (slotId: String, paramsJson: String?) -> Unit,
    onSelectionOrDocumentUpdated: (state: AndroidSelectionState, contentMutated: Boolean) -> Unit,
    onDocumentMutated: () -> Unit,
    onShowMessage: (String) -> Unit,
    modifier: Modifier = Modifier,
    runtime: AndroidAppRuntime? = null,
    editionIntegration: EditionIntegration? = null,
    aboutInfoLines: List<String> = emptyList(),
    aboutLicensePrompt: AndroidEditionLicensePrompt? = null,
    isExternalNetworkBlocked: Boolean = false,
    hiddenClassicToolbarIds: Set<String> = emptySet(),
    onToggleClassicToolbarVisibility: (String) -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    val density = LocalDensity.current
    val viewportState = rememberDocumentViewportState()
    val handleTipBiasPx = with(density) { 4.dp.toPx() }

    var editableViewRef by remember { mutableStateOf<DocumentEditableView?>(null) }
    var a11yDelegateRef by remember { mutableStateOf<DocumentAccessibilityDelegate?>(null) }
    var a11yNodes by remember { mutableStateOf<List<A11yVirtualNode>>(emptyList()) }

    val activeFloatingFormats = remember(ribbonTabs) {
        WorkspaceActionRouter.computeActiveFloatingFormats(ribbonTabs)
    }

    val currentA11yPageIndex = (selectionState?.caretPageIndex?.toInt() ?: viewportState.visiblePageIndex())
        .coerceIn(0, (pages.size - 1).coerceAtLeast(0))

    val currentTapPage by rememberUpdatedState(onTapPage)
    val currentSelectionListener by rememberUpdatedState(onSelectionOrDocumentUpdated)
    val currentA11yPage by rememberUpdatedState(currentA11yPageIndex)

    fun dispatchUiAction(action: WorkspaceUiAction) {
        when (action) {
            WorkspaceUiAction.NewBlankDocument -> onNewBlankDocument()
            WorkspaceUiAction.BackToStart -> onBackToStart()
            WorkspaceUiAction.NewWindow -> onNewWindow()
            WorkspaceUiAction.OpenDocumentPicker -> onOpenDocument()
            WorkspaceUiAction.SaveDocument -> onSave()
            WorkspaceUiAction.SaveAsDocument -> onSaveAs()
            is WorkspaceUiAction.ExportDocument -> onExport(action.format)
            WorkspaceUiAction.PrintDocument -> onPrint()
            WorkspaceUiAction.ToggleChromeMode -> onToggleChromeMode()
            is WorkspaceUiAction.ToggleDarkCanvas -> onToggleDarkCanvas(action.enabled)
            is WorkspaceUiAction.ToggleDarkUi -> onToggleDarkUi(action.enabled)
            is WorkspaceUiAction.ToggleRibbonCollapsed -> onToggleRibbonCollapsed(action.collapsed)
            is WorkspaceUiAction.SelectViewMode -> onSelectViewMode(action.mode)
            is WorkspaceUiAction.SetSidePane -> onSelectSidePane(action.pane)
            WorkspaceUiAction.ClipboardCut -> {
                scope.launch {
                    val copied = withContext(Dispatchers.IO) { clipboardBridge.cutSelection(doc) }
                    if (copied != null) {
                        val state = withContext(Dispatchers.IO) { runCatching { doc.selectionState() }.getOrNull() }
                        if (state != null) {
                            onSelectionOrDocumentUpdated(state, true)
                        } else {
                            onDocumentMutated()
                        }
                    }
                }
            }
            WorkspaceUiAction.ClipboardCopy -> {
                scope.launch {
                    val copied = withContext(Dispatchers.IO) { clipboardBridge.copySelection(doc) }
                    if (copied != null) {
                        onShowMessage("Copied to clipboard")
                    }
                }
            }
            is WorkspaceUiAction.ClipboardPaste -> {
                scope.launch {
                    val applied = withContext(Dispatchers.IO) {
                        clipboardBridge.pasteFromClipboard(doc, action.pasteMode)
                    }
                    if (applied) {
                        val state = withContext(Dispatchers.IO) { runCatching { doc.selectionState() }.getOrNull() }
                        if (state != null) {
                            onSelectionOrDocumentUpdated(state, true)
                        } else {
                            onDocumentMutated()
                        }
                    }
                }
            }
            WorkspaceUiAction.LaunchPhotoPicker -> onLaunchPhotoPicker()
            is WorkspaceUiAction.OpenDialog -> onOpenDialog(action.dialog)
            WorkspaceUiAction.CancelIme -> {
                scope.launch {
                    val state = withContext(Dispatchers.IO) { runCatching { doc.selectionState() }.getOrNull() }
                    if (state != null) {
                        onSelectionOrDocumentUpdated(state, false)
                    }
                }
            }
            WorkspaceUiAction.ShowKeytipsHint -> {
                if (chromeMode == ChromeMode.RIBBON && ribbonCollapsed) {
                    onToggleRibbonCollapsed(false)
                }
                onShowMessage("Ribbon shortcuts active — press Tab or tap any Ribbon control")
            }
            is WorkspaceUiAction.ExecuteSlot -> onExecuteSlotAction(action.slotId, null)
        }
    }

    LaunchedEffect(doc) {
        editableViewRef?.attachDocument(doc)
        editableViewRef?.requestFocus()
    }

    LaunchedEffect(selectionState) {
        if (selectionState != null) {
            editableViewRef?.syncSelectionToIme(selectionState)
        }
    }

    LaunchedEffect(
        selectionState?.caretPageIndex,
        selectionState?.caretXPt,
        selectionState?.caretTopPt,
        selectionState?.caretHeightPt,
        viewportState.layout,
    ) {
        val sel = selectionState ?: return@LaunchedEffect
        if (viewportState.canvasWidthPx > 0 && viewportState.canvasHeightPx > 0) {
            viewportState.ensureCaretVisible(
                pageIndex = sel.caretPageIndex.toInt(),
                xPt = sel.caretXPt,
                yPt = sel.caretTopPt,
                heightPt = sel.caretHeightPt,
            )
        }
    }

    LaunchedEffect(doc, currentA11yPageIndex, documentMutationTick) {
        val parsedNodes = withContext(Dispatchers.IO) {
            runCatching {
                val json = doc.accessibilityTreeJson(currentA11yPageIndex.toUInt())
                A11yTreeParser.parse(json).nodes
            }.getOrDefault(emptyList())
        }
        a11yNodes = parsedNodes
    }

    LaunchedEffect(
        a11yDelegateRef,
        a11yNodes,
        currentA11yPageIndex,
        viewportState.layout,
        viewportState.scrollX,
        viewportState.scrollY,
    ) {
        val delegate = a11yDelegateRef ?: return@LaunchedEffect
        val origin = viewportState.pageScreenOrigin(currentA11yPageIndex)
        val scale = viewportState.layout.pxPerPt.takeIf { it > 0f } ?: 1f
        if (origin != null) {
            delegate.updateNodes(
                nodes = a11yNodes,
                scaleX = scale,
                scaleY = scale,
                offsetXPx = origin.x,
                offsetYPx = origin.y,
            )
        } else {
            delegate.updateNodes(emptyList(), scale, scale, 0f, 0f)
        }
    }

    val pageToScreenOffset = remember(
        viewportState.layout,
        viewportState.scrollX,
        viewportState.scrollY,
    ) {
        { pageIndex: Int, xPt: Double, yPt: Double ->
            viewportState.pageToScreenOffset(pageIndex, xPt, yPt)
        }
    }

    AdaptiveScaffold(
        summary = summary,
        badges = badges,
        chromeMode = chromeMode,
        ribbonTabs = ribbonTabs,
        classicMenus = classicMenus,
        classicToolbars = classicToolbars,
        qatSlots = qatSlots,
        customQatSlotIds = customQatSlotIds,
        ribbonCollapsed = ribbonCollapsed,
        activeSidePane = activeSidePane,
        sidePaneSnapshotJson = sidePaneSnapshotJson,
        isBusy = isBusy,
        currentPageNumber = viewportState.visiblePageIndex() + 1,
        darkUi = darkUi,
        onToggleDarkUi = onToggleDarkUi,
        onBackToStart = onBackToStart,
        onToggleChromeMode = onToggleChromeMode,
        onToggleRibbonCollapsed = onToggleRibbonCollapsed,
        onUpdateCustomQatSlots = onUpdateCustomQatSlots,
        hiddenClassicToolbarIds = hiddenClassicToolbarIds,
        onToggleClassicToolbarVisibility = onToggleClassicToolbarVisibility,
        onSlotClick = { slot ->
            if (slot.id.startsWith("pro.") && editionIntegration?.hasEditionActions() == true) {
                editionIntegration.openActionsSheet(
                    initialActionId = if (slot.id == "pro.actions") null else slot.id,
                )
            } else {
                dispatchUiAction(
                    WorkspaceActionRouter.routeSlotClick(
                        slotId = slot.id,
                        activeSidePane = activeSidePane,
                        ribbonCollapsed = ribbonCollapsed,
                        darkCanvas = summary.darkCanvas,
                        darkUi = darkUi,
                    ),
                )
            }
        },
        onQuickUndo = { onExecuteSlotAction("edit.undo", null) },
        onQuickRedo = { onExecuteSlotAction("edit.redo", null) },
        onQuickSave = onSave,
        onQuickOpen = onOpenDocument,
        onSelectSidePane = onSelectSidePane,
        onRefreshSidePane = onRefreshSidePane,
        onExecuteSidePaneCommand = onExecuteCommand,
        onJumpToHeading = { heading ->
            viewportState.scrollToPage(heading.pageIndex)
            onExecuteCommand(
                "nav.goTo",
                JsonPayloadBuilder.obj("kind" to "page", "value" to heading.pageNumber.toString()),
            )
        },
        onSelectViewMode = { modeId -> onSelectViewMode(ViewModeOption.fromId(modeId)) },
        onToggleDarkCanvas = onToggleDarkCanvas,
        onZoomChange = onZoomChange,
        onZoomSettled = onZoomSettled,
        onBadgeClick = { badge ->
            val routed = WorkspaceActionRouter.routeBadgeAction(badge.actionId)
            if (routed != null) {
                dispatchUiAction(routed)
            } else if (editionIntegration != null && badge.actionId != null) {
                editionIntegration.onBadgeClicked(badge.actionId)
            }
        },
        modifier = modifier,
    ) { contentModifier ->
        DocumentViewport(
            state = viewportState,
            pages = pages,
            tileManager = tileManager,
            zoom = summary.zoom,
            viewMode = summary.viewMode,
            darkCanvas = summary.darkCanvas,
            spreadMode = spreadMode,
            onZoomChange = onZoomChange,
            onZoomSettled = onZoomSettled,
            onWebViewportWidthPtChanged = onWebViewportWidthPtChanged,
            onTapPage = { pageIndex, xPt, yPt, tapCount, extendSelection ->
                onDismissContextMenu()
                editableViewRef?.let { view ->
                    if (!view.hasFocus()) view.requestFocus()
                    if (summary.viewMode != "read_mode") {
                        view.showSoftKeyboard()
                    }
                }
                onTapPage(pageIndex, xPt, yPt, tapCount, extendSelection)
            },
            onContextMenuRequest = { pageIndex, xPt, yPt, anchorPx ->
                onContextMenuRequest(pageIndex, xPt, yPt, anchorPx)
            },
            underlay = { vpState ->
                AndroidView(
                    modifier = Modifier.fillMaxSize(),
                    factory = { ctx ->
                        DocumentEditableView(ctx).also { view ->
                            editableViewRef = view
                            val delegate = DocumentAccessibilityDelegate(
                                view = view,
                                onNodeActivated = { node ->
                                    val centerXPt = ((node.leftPt + node.rightPt) * 0.5).toDouble()
                                    val centerYPt = ((node.topPt + node.bottomPt) * 0.5).toDouble()
                                    currentTapPage(currentA11yPage, centerXPt, centerYPt, 1, false)
                                },
                            )
                            a11yDelegateRef = delegate
                            view.setDocumentAccessibilityDelegate(delegate)
                            view.attachDocument(doc)
                            view.documentInputListener = object : DocumentInputListener {
                                override fun onDocumentInputUpdated(
                                    state: AndroidSelectionState,
                                    contentMutated: Boolean,
                                ) {
                                    currentSelectionListener(state, contentMutated)
                                }
                            }
                            view.onUiActionRequested = { actionId ->
                                WorkspaceActionRouter.routeUiAction(actionId)?.let(::dispatchUiAction)
                            }
                            view.isPointOverText = { xPx, yPx ->
                                vpState.isPointOverPage(xPx, yPx)
                            }
                        }
                    },
                    update = { view ->
                        editableViewRef = view
                        view.attachDocument(doc)
                        view.documentInputListener = object : DocumentInputListener {
                            override fun onDocumentInputUpdated(
                                state: AndroidSelectionState,
                                contentMutated: Boolean,
                            ) {
                                currentSelectionListener(state, contentMutated)
                            }
                        }
                        view.onUiActionRequested = { actionId ->
                            WorkspaceActionRouter.routeUiAction(actionId)?.let(::dispatchUiAction)
                        }
                        view.isPointOverText = { xPx, yPx ->
                            vpState.isPointOverPage(xPx, yPx)
                        }
                    },
                )
            },
            overlay = { vpState ->
                SelectionOverlay(
                    selectionState = selectionState,
                    pageToScreenOffset = pageToScreenOffset,
                    pxPerPt = vpState.layout.pxPerPt,
                    isFocused = activeDialog == null && summary.viewMode != "read_mode",
                    contextMenuSnapshot = contextMenuSnapshot,
                    contextMenuAnchorPx = contextMenuAnchorPx,
                    onDismissContextMenu = onDismissContextMenu,
                    onDragHandle = { isStartHandle, screenX, screenY ->
                        val hit = vpState.screenToPagePoint(
                            screenX = screenX,
                            screenY = (screenY - handleTipBiasPx).coerceAtLeast(0f),
                            clampToNearestPage = true,
                        )
                        if (hit != null) {
                            onDragSelectionHandle(isStartHandle, hit.pageIndex, hit.xPt, hit.yPt)
                        }
                    },
                    onDragHandleFinished = onDragSelectionHandleFinished,
                    onCut = { dispatchUiAction(WorkspaceUiAction.ClipboardCut) },
                    onCopy = { dispatchUiAction(WorkspaceUiAction.ClipboardCopy) },
                    onPaste = { mode -> dispatchUiAction(WorkspaceUiAction.ClipboardPaste(mode)) },
                    onToggleBold = { onExecuteSlotAction("text.bold", null) },
                    onToggleItalic = { onExecuteSlotAction("text.italic", null) },
                    onToggleUnderline = { onExecuteSlotAction("text.underline", null) },
                    onAddComment = {
                        onSelectSidePane(SidePaneKind.COMMENTS)
                        onExecuteSlotAction("comment.new", null)
                    },
                    onUndo = { onExecuteSlotAction("edit.undo", null) },
                    onRedo = { onExecuteSlotAction("edit.redo", null) },
                    onApplySpellingSuggestion = { replacement ->
                        onExecuteCommand(
                            "proof.replaceMisspelling",
                            JsonPayloadBuilder.obj("replacement" to replacement),
                        )
                    },
                    onIgnoreSpellingWord = { word ->
                        onExecuteCommand(
                            "proof.ignoreWord",
                            JsonPayloadBuilder.obj("word" to word),
                        )
                    },
                    onAddSpellingWordToDictionary = { word ->
                        onExecuteCommand(
                            "proof.addCustomWord",
                            JsonPayloadBuilder.obj("word" to word),
                        )
                    },
                    onApplyGrammarSuggestion = { issue, replacement ->
                        onExecuteCommand(
                            "proof.replaceMisspelling",
                            JsonPayloadBuilder.obj(
                                "paragraphId" to issue.paragraphId,
                                "start" to issue.utf16Start,
                                "end" to issue.utf16End,
                                "replacement" to replacement,
                            ),
                        )
                    },
                    onApplySynonym = { synonym ->
                        onExecuteCommand(
                            "proof.replaceWithSynonym",
                            JsonPayloadBuilder.obj("synonym" to synonym),
                        )
                    },
                    onAcceptChange = {
                        onExecuteCommand(
                            "review.acceptChange",
                            JsonPayloadBuilder.obj("groupId" to contextMenuSnapshot?.activeRevisionGroupId),
                        )
                    },
                    onRejectChange = {
                        onExecuteCommand(
                            "review.rejectChange",
                            JsonPayloadBuilder.obj("groupId" to contextMenuSnapshot?.activeRevisionGroupId),
                        )
                    },
                    onEditComment = {
                        onSelectSidePane(SidePaneKind.COMMENTS)
                    },
                    onRemoveComment = {
                        val commentId = contextMenuSnapshot?.activeCommentId
                        if (commentId != null) {
                            onExecuteCommand(
                                "comment.delete",
                                JsonPayloadBuilder.obj("commentId" to commentId.toString()),
                            )
                        }
                    },
                    activeFloatingFormats = activeFloatingFormats,
                    modifier = Modifier.fillMaxSize(),
                )
            },
            modifier = contentModifier,
        )
    }

    DialogHost(
        activeDialog = activeDialog,
        doc = doc,
        state = dialogHostState,
        callbacks = dialogHostCallbacks,
        onOpenDialog = onOpenDialog,
        onDocumentMutated = onDocumentMutated,
        aboutInfoLines = aboutInfoLines,
        aboutLicensePrompt = aboutLicensePrompt,
        isExternalNetworkBlocked = isExternalNetworkBlocked,
        onDismiss = onDismissDialog,
    )

    editionIntegration?.RenderActionsSheet(
        runtime = runtime,
        doc = doc,
        onDocumentReloaded = onDocumentMutated,
        onShowMessage = onShowMessage,
    )
}
