package dev.rocx

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.print.PrintManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.lifecycle.lifecycleScope
import dev.rocx.a11y.LocaleSyncHelper
import dev.rocx.canvas.TileManager
import dev.rocx.chrome.ChromeMode
import dev.rocx.chrome.QatSlotRegistry
import dev.rocx.chrome.SharedPreferencesToolbarBackend
import dev.rocx.chrome.ToolbarPreferencesStore
import dev.rocx.dialogs.ActiveTabletDialog
import dev.rocx.dialogs.DialogHost
import dev.rocx.dialogs.DialogHostCallbacks
import dev.rocx.dialogs.DialogHostState
import dev.rocx.input.AndroidClipboardBridge
import dev.rocx.input.ContextMenuSnapshot
import dev.rocx.input.ContextMenuSnapshotParser
import dev.rocx.io.RecentDocumentEntry
import dev.rocx.io.RocxPrintAdapter
import dev.rocx.io.SafDocumentIO
import dev.rocx.io.SafFormatRegistry
import dev.rocx.panes.SidePaneKind
import dev.rocx.pro.EditionIntegration
import dev.rocx.pro.EditionIntegrationFactory
import dev.rocx.proofing.PackDownloadScheduler
import dev.rocx.proofing.PackNetworkPolicy
import dev.rocx.recovery.AutoRecoverCoordinator
import dev.rocx.sandbox.AndroidSandboxTransportImpl
import dev.rocx.ui.ExportFormatOption
import dev.rocx.ui.StartScreen
import dev.rocx.ui.ViewModeOption
import dev.rocx.ui.WorkspaceScreen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidChromeSlot
import uniffi.rocx_android.AndroidClassicMenu
import uniffi.rocx_android.AndroidClassicToolbar
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidDocumentSummary
import uniffi.rocx_android.AndroidEditionBadge
import uniffi.rocx_android.AndroidEditionInfo
import uniffi.rocx_android.AndroidEditionLicensePrompt
import uniffi.rocx_android.AndroidPageMetrics
import uniffi.rocx_android.AndroidPolicyConfig
import uniffi.rocx_android.AndroidProofPackSpec
import uniffi.rocx_android.AndroidRecoverableDraft
import uniffi.rocx_android.AndroidRibbonTab
import uniffi.rocx_android.AndroidSelectionState
import java.io.File
import java.util.Locale

/**
 * Predictive-back resolution action prioritized from transient overlays down to session exit.
 */
enum class BackNavigationAction {
    DISMISS_DIALOG,
    DISMISS_CONTEXT_MENU,
    CLOSE_SIDE_PANE,
    PROMPT_UNSAVED_CHANGES,
    CLOSE_SESSION,
    PASS_TO_SYSTEM,
}

/**
 * Pure Kotlin decision policy for Android Predictive Back and toolbar Back navigation.
 */
object BackNavigationPolicy {
    fun resolveBackAction(
        hasActiveDialog: Boolean,
        hasContextMenu: Boolean,
        hasActiveSidePane: Boolean,
        hasActiveSession: Boolean,
        isSessionDirty: Boolean,
    ): BackNavigationAction = when {
        hasActiveDialog -> BackNavigationAction.DISMISS_DIALOG
        hasContextMenu -> BackNavigationAction.DISMISS_CONTEXT_MENU
        hasActiveSidePane -> BackNavigationAction.CLOSE_SIDE_PANE
        hasActiveSession && isSessionDirty -> BackNavigationAction.PROMPT_UNSAVED_CHANGES
        hasActiveSession -> BackNavigationAction.CLOSE_SESSION
        else -> BackNavigationAction.PASS_TO_SYSTEM
    }
}

/**
 * Pure Kotlin startup AutoRecover decision helper.
 */
object RecoveryStartupPlanner {
    fun verifiedDiscardTarget(draft: AndroidRecoverableDraft, current: List<AndroidRecoverableDraft>): String? =
        current.singleOrNull { it.documentId == draft.documentId }?.takeIf { it == draft }?.documentId

    fun shouldPromptOnStartup(
        draftCount: Int,
        hasActiveSession: Boolean,
        hasActiveDialog: Boolean,
    ): Boolean = draftCount > 0 && !hasActiveSession && !hasActiveDialog
}

private data class ActiveDocumentSession(
    val doc: AndroidDocumentHandle,
    val tileManager: TileManager,
    val sourceUri: Uri?,
    val summary: AndroidDocumentSummary,
    val pages: List<AndroidPageMetrics>,
    val badges: List<AndroidEditionBadge>,
    val selectionState: AndroidSelectionState?,
    val chromeMode: ChromeMode = ChromeMode.RIBBON,
    val ribbonTabs: List<AndroidRibbonTab> = emptyList(),
    val classicMenus: List<AndroidClassicMenu> = emptyList(),
    val classicToolbars: List<AndroidClassicToolbar> = emptyList(),
    val qatSlots: List<AndroidChromeSlot> = emptyList(),
    val customQatSlotIds: List<String> = QatSlotRegistry.DEFAULT_QAT_SLOTS,
    val ribbonCollapsed: Boolean = false,
    val activeSidePane: SidePaneKind? = null,
    val sidePaneSnapshotJson: String = "{}",
    val spreadMode: Boolean = false,
)

class MainActivity : ComponentActivity() {
    private var runtime: AndroidAppRuntime? = null
    private lateinit var clipboardBridge: AndroidClipboardBridge
    private lateinit var editionIntegration: EditionIntegration
    private lateinit var toolbarPrefsStore: ToolbarPreferencesStore

    private var editionInfoState by mutableStateOf(
        AndroidEditionInfo(
            id = if (BuildConfig.IS_PRO) "pro" else "community",
            displayName = if (BuildConfig.IS_PRO) "Rocx Pro" else "Rocx",
            capabilities = emptyList(),
            isCommunity = !BuildConfig.IS_PRO,
        ),
    )
    private var aboutInfoLines by mutableStateOf<List<String>>(emptyList())
    private var aboutLicensePrompt by mutableStateOf<AndroidEditionLicensePrompt?>(null)
    private var isNetworkBlocked by mutableStateOf(BuildConfig.IS_AIRGAPPED)
    private var activeSession by mutableStateOf<ActiveDocumentSession?>(null)
    private var recentDocuments by mutableStateOf<List<RecentDocumentEntry>>(emptyList())
    private var recoverableDrafts by mutableStateOf<List<AndroidRecoverableDraft>>(emptyList())
    private var isBusy by mutableStateOf(false)
    private var pendingSnackbarMessage by mutableStateOf<String?>(null)

    private var activeDialog by mutableStateOf<ActiveTabletDialog?>(null)
    private var darkUi by mutableStateOf(false)
    private var wordCountMethodId by mutableStateOf(dev.rocx.dialogs.WordCountMethodOption.UAX29.id)
    private var savedChromeMode by mutableStateOf(ChromeMode.RIBBON)
    private var savedRibbonCollapsed by mutableStateOf(false)
    private var savedCustomQatSlotIds by mutableStateOf(QatSlotRegistry.DEFAULT_QAT_SLOTS)
    private var hiddenClassicToolbarIds by mutableStateOf<Set<String>>(emptySet())
    private var activeLocaleTag by mutableStateOf("en-US")
    private var layoutDirection by mutableStateOf(LayoutDirection.Ltr)

    private var availableFonts by mutableStateOf<List<String>>(emptyList())
    private var supportedLocales by mutableStateOf<List<String>>(emptyList())
    private var supportedImportExtensions by mutableStateOf<List<String>>(emptyList())
    private var proofingPacks by mutableStateOf<List<AndroidProofPackSpec>>(emptyList())

    private var compareOriginalPath by mutableStateOf("")
    private var compareRevisedPath by mutableStateOf("")
    private var masterSubdocPath by mutableStateOf("")

    private var contextMenuSnapshot by mutableStateOf<ContextMenuSnapshot?>(null)
    private var contextMenuAnchorPx by mutableStateOf<Offset?>(null)
    private var documentMutationTick by mutableLongStateOf(0L)

    private var pendingSaveAsFormat: String = "docx"
    private var pendingCloseAfterSave: Boolean = false
    private var pendingExportFormat: String = "pdf"
    private var dragHandleJob: Job? = null

    private val openDocumentLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            openUri(uri)
        }
    }

    private var recoveryError by mutableStateOf<String?>(null)
    private var pendingCleanCopy: ByteArray? = null
    private var preparingCleanCopy = false
    private val cleanCopyLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val bytes = pendingCleanCopy
        pendingCleanCopy = null
        val uri = result.data?.data
        if (result.resultCode == Activity.RESULT_OK && uri != null && bytes != null && uri != activeSession?.sourceUri) {
            lifecycleScope.launch {
                runCatching { withContext(Dispatchers.IO) { SafDocumentIO.writeDocumentBytes(this@MainActivity, uri, bytes) } }
                    .onSuccess { pendingSnackbarMessage = getString(R.string.ux_clean) }
                    .onFailure { pendingSnackbarMessage = it.message }
            }
        }
    }

    private val saveAsLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        val closeAfter = pendingCloseAfterSave
        pendingCloseAfterSave = false
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            saveSessionToUri(uri, pendingSaveAsFormat, closeAfterSave = closeAfter)
        }
    }

    private val exportLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            exportSessionToUri(uri, pendingExportFormat)
        }
    }

    private val photoPickerLauncher = registerForActivityResult(
        ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) {
            insertImageFromUri(uri)
        }
    }

    private val compareOriginalPickerLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            stageSafFileForSandbox(uri, subdir = "compare", prefix = "original") { path ->
                compareOriginalPath = path
            }
        }
    }

    private val compareRevisedPickerLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            stageSafFileForSandbox(uri, subdir = "compare", prefix = "revised") { path ->
                compareRevisedPath = path
            }
        }
    }

    private val masterSubdocPickerLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            stageSafFileForSandbox(uri, subdir = "master", prefix = "subdoc") { path ->
                masterSubdocPath = path
            }
        }
    }

    private val licensePickerLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uri = result.data?.data ?: return@registerForActivityResult
            installLicenseFromUri(uri)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        clipboardBridge = AndroidClipboardBridge(applicationContext)
        editionIntegration = EditionIntegrationFactory.create(applicationContext)
        val initialPolicy = editionIntegration.currentPolicy()
        isNetworkBlocked = BuildConfig.IS_AIRGAPPED || initialPolicy.blockExternalNetwork
        darkUi = loadDarkUiPreference()
        wordCountMethodId = loadWordCountMethodPreference()
        toolbarPrefsStore = ToolbarPreferencesStore(
            SharedPreferencesToolbarBackend(getSharedPreferences(UI_PREFS_NAME, MODE_PRIVATE)),
        )
        val toolbarPrefs = toolbarPrefsStore.load()
        savedChromeMode = toolbarPrefs.chromeMode
        savedRibbonCollapsed = toolbarPrefs.ribbonCollapsed
        savedCustomQatSlotIds = toolbarPrefs.customQatSlotIds
        hiddenClassicToolbarIds = toolbarPrefs.hiddenClassicToolbarIds
        val initialTag = LocaleSyncHelper.currentApplicationLocaleTag(this)
            ?: Locale.getDefault().toLanguageTag().ifBlank { "en-US" }
        activeLocaleTag = initialTag
        layoutDirection = LocaleSyncHelper.layoutDirectionForRtl(LocaleSyncHelper.isRtlLanguageTag(initialTag))

        val initializedRuntime = runCatching {
            AndroidAppRuntime(
                filesDir = filesDir.canonicalPath,
                transport = AndroidSandboxTransportImpl(applicationContext),
                auditSink = editionIntegration.auditSink(),
            )
        }.onFailure { err ->
            pendingSnackbarMessage = "Failed to initialize runtime: ${err.message}"
        }.getOrNull()

        runtime = initializedRuntime
        if (initializedRuntime != null) {
            runCatching { initializedRuntime.applyPolicy(initialPolicy) }
            editionInfoState = initializedRuntime.editionInfo()
            aboutInfoLines = runCatching { initializedRuntime.aboutInfoLines() }.getOrDefault(emptyList())
            aboutLicensePrompt = runCatching { initializedRuntime.aboutLicensePrompt() }.getOrNull()
            availableFonts = runCatching { initializedRuntime.availableFontFamilies() }.getOrDefault(emptyList())
            supportedLocales = runCatching { initializedRuntime.supportedLocales() }.getOrDefault(emptyList())
            supportedImportExtensions = runCatching { initializedRuntime.supportedImportExtensions() }.getOrDefault(emptyList())
            proofingPacks = runCatching { initializedRuntime.proofingPackCatalog() }.getOrDefault(emptyList())
        }
        recentDocuments = SafDocumentIO.loadRecentDocuments(this)

        handleIncomingIntent(intent)
        checkStartupRecoveryDrafts()

        setContent {
            val session = activeSession
            val colorScheme = if (darkUi) darkColorScheme() else lightColorScheme()
            val snackbarHostState = remember { SnackbarHostState() }

            LaunchedEffect(pendingSnackbarMessage) {
                val msg = pendingSnackbarMessage ?: return@LaunchedEffect
                snackbarHostState.showSnackbar(msg)
                pendingSnackbarMessage = null
            }

            // Periodic AutoRecover snapshot flush while a document is open and dirty.
            LaunchedEffect(session?.doc) {
                val openDoc = session?.doc ?: return@LaunchedEffect
                val recoveryDir = AutoRecoverCoordinator.recoveryDir(this@MainActivity)
                while (true) {
                    delay(AUTO_RECOVER_INTERVAL_MS)
                    val current = activeSession
                    if (current != null && current.doc === openDoc && current.summary.dirty) {
                        withContext(Dispatchers.IO) {
                            runCatching { AutoRecoverCoordinator.flushDraft(openDoc, recoveryDir) }
                        }
                    }
                }
            }

            val backAction = BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = activeDialog != null,
                hasContextMenu = contextMenuSnapshot != null,
                hasActiveSidePane = session?.activeSidePane != null,
                hasActiveSession = session != null,
                isSessionDirty = session?.summary?.dirty == true,
            )
            BackHandler(enabled = backAction != BackNavigationAction.PASS_TO_SYSTEM) {
                when (backAction) {
                    BackNavigationAction.DISMISS_DIALOG -> activeDialog = null
                    BackNavigationAction.DISMISS_CONTEXT_MENU -> dismissContextMenu()
                    BackNavigationAction.CLOSE_SIDE_PANE -> selectSidePane(null)
                    BackNavigationAction.PROMPT_UNSAVED_CHANGES -> {
                        activeDialog = ActiveTabletDialog.UnsavedChangesPrompt
                    }
                    BackNavigationAction.CLOSE_SESSION -> closeActiveSession()
                    BackNavigationAction.PASS_TO_SYSTEM -> Unit
                }
            }

            val dialogState = buildDialogHostState(session)
            val dialogCallbacks = buildDialogHostCallbacks()

            CompositionLocalProvider(LocalLayoutDirection provides layoutDirection) {
                MaterialTheme(colorScheme = colorScheme) {
                    Scaffold(
                        snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
                    ) { innerPadding ->
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(innerPadding),
                        ) {
                            if (session == null) {
                                StartScreen(
                                    editionInfo = editionInfoState,
                                    recentDocuments = recentDocuments,
                                    isBusy = isBusy,
                                    recoverableDraftCount = recoverableDrafts.size,
                                    darkUi = darkUi,
                                    onNewBlankDocument = { createBlankDocument() },
                                    onOpenDocument = {
                                        openDocumentLauncher.launch(SafDocumentIO.createOpenDocumentIntent())
                                    },
                                    onNewWindow = { SafDocumentIO.launchNewWindow(this@MainActivity) },
                                    onOpenRecent = { entry -> openUri(Uri.parse(entry.uriString)) },
                                    onRemoveRecent = { entry ->
                                        SafDocumentIO.removeRecentDocument(this@MainActivity, entry.uriString)
                                        recentDocuments = SafDocumentIO.loadRecentDocuments(this@MainActivity)
                                    },
                                    onClearRecent = {
                                        SafDocumentIO.clearRecentDocuments(this@MainActivity)
                                        recentDocuments = emptyList()
                                    },
                                    onOpenRecoveryPrompt = {
                                        activeDialog = ActiveTabletDialog.RecoveryPrompt
                                    },
                                    onToggleDarkUi = { enabled -> updateDarkUi(enabled) },
                                    onOpenSettings = { activeDialog = ActiveTabletDialog.Settings },
                                    onOpenAbout = { activeDialog = ActiveTabletDialog.About },
                                )

                                DialogHost(
                                    activeDialog = activeDialog,
                                    doc = null,
                                    state = dialogState,
                                    callbacks = dialogCallbacks,
                                    onOpenDialog = { next -> activeDialog = next },
                                    aboutInfoLines = aboutInfoLines,
                                    aboutLicensePrompt = aboutLicensePrompt,
                                    isExternalNetworkBlocked = isNetworkBlocked,
                                    onDismiss = { activeDialog = null },
                                )
                            } else {
                                WorkspaceScreen(
                                    doc = session.doc,
                                    summary = session.summary,
                                    pages = session.pages,
                                    badges = session.badges,
                                    tileManager = session.tileManager,
                                    selectionState = session.selectionState,
                                    chromeMode = session.chromeMode,
                                    ribbonTabs = session.ribbonTabs,
                                    classicMenus = session.classicMenus,
                                    classicToolbars = session.classicToolbars,
                                    qatSlots = session.qatSlots,
                                    customQatSlotIds = session.customQatSlotIds,
                                    ribbonCollapsed = session.ribbonCollapsed,
                                    activeSidePane = session.activeSidePane,
                                    sidePaneSnapshotJson = session.sidePaneSnapshotJson,
                                    spreadMode = session.spreadMode,
                                    darkUi = darkUi,
                                    isBusy = isBusy,
                                    activeDialog = activeDialog,
                                    dialogHostState = dialogState,
                                    dialogHostCallbacks = dialogCallbacks,
                                    clipboardBridge = clipboardBridge,
                                    documentMutationTick = documentMutationTick,
                                    contextMenuSnapshot = contextMenuSnapshot,
                                    contextMenuAnchorPx = contextMenuAnchorPx,
                                    onBackToStart = { requestCloseOrNavigateBack() },
                                    onNewBlankDocument = { createBlankDocument() },
                                    onNewWindow = { SafDocumentIO.launchNewWindow(this@MainActivity) },
                                    onOpenDocument = {
                                        openDocumentLauncher.launch(SafDocumentIO.createOpenDocumentIntent())
                                    },
                                    onSave = { saveActiveSession(closeAfterSave = false) },
                                    onSaveAs = { launchSaveAs(closeAfterSave = false) },
                                    onExport = { option -> launchExport(option) },
                                    onPrint = { printActiveSession() },
                                    onSelectViewMode = { mode -> updateViewMode(mode) },
                                    onZoomChange = { zoom -> updateZoomLocal(zoom) },
                                    onZoomSettled = { zoom -> commitZoomToCore(zoom) },
                                    onToggleDarkCanvas = { enabled -> updateDarkCanvas(enabled) },
                                    onToggleDarkUi = { enabled -> updateDarkUi(enabled) },
                                    onToggleChromeMode = { toggleChromeMode() },
                                    onToggleRibbonCollapsed = { collapsed -> updateRibbonCollapsed(collapsed) },
                                    onUpdateCustomQatSlots = { ids -> updateCustomQatSlots(ids) },
                                    hiddenClassicToolbarIds = hiddenClassicToolbarIds,
                                    onToggleClassicToolbarVisibility = { toolbarId ->
                                        toggleClassicToolbarVisibility(toolbarId)
                                    },
                                    onSelectSidePane = { pane -> selectSidePane(pane) },
                                    onRefreshSidePane = { refreshActiveSidePane() },
                                    onOpenDialog = { dialog -> activeDialog = dialog },
                                    onDismissDialog = { activeDialog = null },
                                    onLaunchPhotoPicker = { launchPhotoPicker() },
                                    onWebViewportWidthPtChanged = { widthPt -> updateWebViewportWidth(widthPt) },
                                    onTapPage = { pageIndex, xPt, yPt, tapCount, extendSelection ->
                                        handleTapSelect(pageIndex, xPt, yPt, tapCount, extendSelection)
                                    },
                                    onDragSelectionHandle = { isStart, pageIndex, xPt, yPt ->
                                        handleDragSelection(isStart, pageIndex, xPt, yPt)
                                    },
                                    onDragSelectionHandleFinished = { refreshChromeAndPaneOnly() },
                                    onContextMenuRequest = { pageIndex, xPt, yPt, anchorPx ->
                                        openContextMenuAt(pageIndex, xPt, yPt, anchorPx)
                                    },
                                    onDismissContextMenu = { dismissContextMenu() },
                                    onExecuteCommand = { commandId, paramsJson ->
                                        executeDocumentCommand(commandId, paramsJson)
                                    },
                                    onExecuteSlotAction = { slotId, paramsJson ->
                                        executeChromeSlotAction(slotId, paramsJson)
                                    },
                                    onSelectionOrDocumentUpdated = { state, contentMutated ->
                                        handleDocumentInputUpdated(state, contentMutated)
                                    },
                                    onDocumentMutated = { refreshSessionAfterMutation(invalidateTiles = true) },
                                    onShowMessage = { msg -> pendingSnackbarMessage = msg },
                                    runtime = runtime,
                                    editionIntegration = editionIntegration,
                                    aboutInfoLines = aboutInfoLines,
                                    aboutLicensePrompt = aboutLicensePrompt,
                                    isExternalNetworkBlocked = isNetworkBlocked,
                                )
                            }

                            if (isBusy) {
                                LinearProgressIndicator(
                                    modifier = Modifier.align(Alignment.TopCenter),
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        activeSession?.tileManager?.onTrimMemory(level)
    }

    override fun onStart() {
        super.onStart()
        editionIntegration.startMdmObservation { policy ->
            applyMdmPolicy(policy)
        }
    }

    override fun onStop() {
        editionIntegration.stopMdmObservation()
        super.onStop()
        val doc = activeSession?.doc ?: return
        val recoveryDir = AutoRecoverCoordinator.recoveryDir(this)
        lifecycleScope.launch(Dispatchers.IO + NonCancellable) {
            runCatching {
                AutoRecoverCoordinator.flushDraft(doc, recoveryDir)
            }
        }
    }

    override fun onDestroy() {
        dragHandleJob?.cancel()
        closeActiveSession()
        runtime?.close()
        runtime = null
        super.onDestroy()
    }

    private fun buildDialogHostState(session: ActiveDocumentSession?): DialogHostState =
        DialogHostState(
            editionInfo = editionInfoState,
            documentSummary = session?.summary,
            availableFonts = availableFonts.ifEmpty { DialogHostState().availableFonts },
            supportedLocales = supportedLocales.ifEmpty { DialogHostState().supportedLocales },
            supportedImportExtensions = supportedImportExtensions,
            proofingPacks = proofingPacks,
            recoverableDrafts = recoverableDrafts,
        recoveryError = recoveryError,
            darkUi = darkUi,
            darkCanvas = session?.summary?.darkCanvas == true,
            spreadMode = session?.spreadMode == true,
            activeLocaleTag = activeLocaleTag,
            activeSelectionText = session?.selectionState?.selectedText.orEmpty(),
            compareOriginalPath = compareOriginalPath,
            compareRevisedPath = compareRevisedPath,
            masterSubdocPath = masterSubdocPath,
            wordCountMethodId = wordCountMethodId,
        )

    private fun buildDialogHostCallbacks(): DialogHostCallbacks = DialogHostCallbacks(
        onLaunchPhotoPicker = { launchPhotoPicker() },
        onPickCompareOriginalDocument = {
            compareOriginalPickerLauncher.launch(SafDocumentIO.createOpenDocumentIntent())
        },
        onPickCompareRevisedDocument = {
            compareRevisedPickerLauncher.launch(SafDocumentIO.createOpenDocumentIntent())
        },
        onPickMasterSubdocument = {
            masterSubdocPickerLauncher.launch(SafDocumentIO.createOpenDocumentIntent())
        },
        onPickLicenseFile = {
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
            }
            licensePickerLauncher.launch(intent)
        },
        onLocaleSelected = { tag -> applyLocaleSelection(tag) },
        onRequestPackDownload = { pack ->
            val blockReason = PackNetworkPolicy.networkBlockReason(
                isAirgappedBuild = BuildConfig.IS_AIRGAPPED,
                policyBlockExternalNetwork = isNetworkBlocked,
            )
            if (blockReason != null) {
                pendingSnackbarMessage = blockReason
            } else {
                val op = PackDownloadScheduler.enqueuePack(this@MainActivity, pack, isNetworkBlocked)
                pendingSnackbarMessage = if (op != null) {
                    "Queued proofing pack download: ${pack.displayName}"
                } else {
                    "Proofing pack downloads are blocked by enterprise policy."
                }
            }
        },
        onToggleDarkUi = { enabled -> updateDarkUi(enabled) },
        onToggleDarkCanvas = { enabled ->
            if (activeSession != null) {
                updateDarkCanvas(enabled)
            }
        },
        onToggleSpreadMode = { enabled ->
            activeSession = activeSession?.copy(spreadMode = enabled)
        },
        onRestoreRecoveryDraft = { docId -> restoreRecoveryDraft(docId) },
        onDiscardRecoveryDraft = ::discardRecoveryDraft,
        onRefreshDrafts = { lifecycleScope.launch { refreshDrafts() } },
        onCleanCopy = ::prepareCleanCopy,
        onSaveAndClose = { saveActiveSession(closeAfterSave = true) },
        onDiscardAndClose = { closeActiveSession() },
        onConfirmLossyFormatSave = { formatId ->
            launchSaveAs(formatIdOverride = formatId, closeAfterSave = false)
        },
        onExportLosslessFormat = { formatId ->
            launchSaveAs(formatIdOverride = formatId, closeAfterSave = false)
        },
        onSaveWordCountMethod = { methodId -> updateWordCountMethod(methodId) },
    )

    private fun checkStartupRecoveryDrafts() {
        lifecycleScope.launch {
            refreshDrafts()
            val drafts = recoverableDrafts
            if (recoveryError != null && activeDialog == null) activeDialog = ActiveTabletDialog.RecoveryPrompt
            if (RecoveryStartupPlanner.shouldPromptOnStartup(
                    draftCount = drafts.size,
                    hasActiveSession = activeSession != null,
                    hasActiveDialog = activeDialog != null,
                )
            ) {
                activeDialog = ActiveTabletDialog.RecoveryPrompt
            }
        }
    }

    private fun restoreRecoveryDraft(documentId: String) {
        val rt = runtime ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                val recoveryDir = AutoRecoverCoordinator.recoveryDir(this@MainActivity)
                val nextSession = withContext(Dispatchers.IO) {
                    val doc = AutoRecoverCoordinator.restoreDraft(rt, recoveryDir, documentId)
                    buildActiveSession(rt, doc, sourceUri = null)
                }
                replaceActiveSession(nextSession)
                refreshDrafts()
                activeDialog = null
                pendingSnackbarMessage = "Recovered draft"
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Failed to recover draft: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun discardRecoveryDraft(draft: AndroidRecoverableDraft) {
        val rt = runtime ?: return
        if (draft !in recoverableDrafts) return
        lifecycleScope.launch {
            val directory = AutoRecoverCoordinator.recoveryDir(this@MainActivity)
            runCatching {
                withContext(Dispatchers.IO) {
                    val current = AutoRecoverCoordinator.listDrafts(rt, directory)
                    val documentId = requireNotNull(RecoveryStartupPlanner.verifiedDiscardTarget(draft, current))
                    AutoRecoverCoordinator.discardDraft(rt, directory, documentId)
                }
            }.onFailure {
                recoveryError = getString(R.string.ux_discard) + " · " + it.message
                return@launch
            }
            refreshDrafts()
        }
    }

    private suspend fun refreshDrafts() {
        val rt = runtime ?: return
        runCatching {
            withContext(Dispatchers.IO) {
                AutoRecoverCoordinator.listDrafts(rt, AutoRecoverCoordinator.recoveryDir(this@MainActivity))
            }
        }.onSuccess {
            recoveryError = null
            recoverableDrafts = it
            if (it.isEmpty() && activeDialog is ActiveTabletDialog.RecoveryPrompt) activeDialog = null
        }.onFailure {
            recoveryError = getString(R.string.ux_recovery) + " · " + it.message
        }
    }

    private fun prepareCleanCopy(payload: String) {
        if (preparingCleanCopy || pendingCleanCopy != null) return
        val session = activeSession ?: return
        val rt = runtime ?: return
        preparingCleanCopy = true
        lifecycleScope.launch {
            try {
                pendingCleanCopy = withContext(Dispatchers.IO) {
                    val copy = rt.openDocumentBytes(
                        bytes = session.doc.exportToBytes("docx"), displayName = "clean.docx",
                        extensionHint = "docx", elevated = false, skipEmbeddedMedia = false,
                    )
                    try {
                        copy.executeCommand("privacy.stripMetadata", payload)
                        copy.exportToBytes("docx")
                    } finally {
                        copy.close()
                    }
                }
                cleanCopyLauncher.launch(SafDocumentIO.createSaveAsDocumentIntent("clean", "docx"))
            } catch (error: Exception) {
                pendingCleanCopy = null
                pendingSnackbarMessage = error.message
            } finally {
                preparingCleanCopy = false
            }
        }
    }

    private fun handleIncomingIntent(incoming: Intent?) {
        if (incoming == null) return
        val action = incoming.action
        val dataUri = incoming.data
        if ((action == Intent.ACTION_VIEW || action == Intent.ACTION_EDIT) && dataUri != null) {
            openUri(dataUri)
        } else if (incoming.getBooleanExtra(SafDocumentIO.EXTRA_START_BLANK_WINDOW, false)) {
            createBlankDocument()
        }
    }

    private fun createBlankDocument() {
        val rt = runtime ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                val nextSession = withContext(Dispatchers.IO) {
                    val doc = rt.newBlankDocument()
                    buildActiveSession(rt, doc, sourceUri = null)
                }
                replaceActiveSession(nextSession)
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Unable to create blank document: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun openUri(uri: Uri) {
        val rt = runtime ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                val nextSession = withContext(Dispatchers.IO) {
                    SafDocumentIO.takePersistablePermission(this@MainActivity, uri, allowWrite = true)
                    val loaded = SafDocumentIO.readDocumentBytes(this@MainActivity, uri)
                    val doc = rt.openDocumentBytes(
                        bytes = loaded.bytes,
                        displayName = loaded.metadata.displayName,
                        extensionHint = loaded.metadata.extensionHint,
                        elevated = false,
                        skipEmbeddedMedia = false,
                    )
                    val session = buildActiveSession(rt, doc, sourceUri = uri)
                    SafDocumentIO.recordRecentDocument(
                        context = this@MainActivity,
                        uri = uri,
                        displayName = loaded.metadata.displayName ?: session.summary.displayName ?: "Untitled",
                        formatId = session.summary.formatId,
                    )
                    session
                }
                recentDocuments = SafDocumentIO.loadRecentDocuments(this@MainActivity)
                replaceActiveSession(nextSession)
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Failed to open document: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun requestCloseOrNavigateBack() {
        val session = activeSession ?: return
        if (session.summary.dirty) {
            activeDialog = ActiveTabletDialog.UnsavedChangesPrompt
        } else {
            closeActiveSession()
        }
    }

    private fun saveActiveSession(closeAfterSave: Boolean) {
        val session = activeSession ?: return
        val uri = session.sourceUri
        val formatId = session.summary.formatId
        if (uri != null && SafFormatRegistry.isNativelyEditableFormat(formatId)) {
            saveSessionToUri(uri, formatId, closeAfterSave = closeAfterSave)
        } else if (session.summary.lossy && !SafFormatRegistry.isNativelyEditableFormat(formatId)) {
            activeDialog = ActiveTabletDialog.LossWarning(
                formatId = formatId,
                targetDisplayName = session.summary.displayName,
            )
        } else {
            launchSaveAs(closeAfterSave = closeAfterSave)
        }
    }

    private fun launchSaveAs(
        formatIdOverride: String? = null,
        closeAfterSave: Boolean = false,
    ) {
        val session = activeSession ?: return
        val formatId = formatIdOverride ?: if (SafFormatRegistry.isNativelyEditableFormat(session.summary.formatId)) {
            session.summary.formatId
        } else {
            "docx"
        }
        pendingSaveAsFormat = formatId
        pendingCloseAfterSave = closeAfterSave
        val suggestedName = session.summary.displayName ?: "Untitled"
        saveAsLauncher.launch(SafDocumentIO.createSaveAsDocumentIntent(suggestedName, formatId))
    }

    private fun saveSessionToUri(
        uri: Uri,
        formatId: String,
        closeAfterSave: Boolean = false,
    ) {
        val rt = runtime ?: return
        val session = activeSession ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                val updated = withContext(Dispatchers.IO) {
                    SafDocumentIO.takePersistablePermission(this@MainActivity, uri, allowWrite = true)
                    val bytes = session.doc.saveToBytes(formatId)
                    SafDocumentIO.writeDocumentBytes(this@MainActivity, uri, bytes)
                    val metadata = SafDocumentIO.queryMetadata(this@MainActivity, uri)
                    val summary = session.doc.summary()
                    val badges = rt.statusBadges(session.doc)
                    SafDocumentIO.recordRecentDocument(
                        context = this@MainActivity,
                        uri = uri,
                        displayName = metadata.displayName ?: summary.displayName ?: "Untitled",
                        formatId = summary.formatId,
                    )
                    session.copy(sourceUri = uri, summary = summary, badges = badges)
                }
                activeSession = updated
                recentDocuments = SafDocumentIO.loadRecentDocuments(this@MainActivity)
                pendingSnackbarMessage = "Document saved"
                if (closeAfterSave) {
                    closeActiveSession()
                }
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Save failed: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun launchExport(option: ExportFormatOption) {
        val session = activeSession ?: return
        pendingExportFormat = option.formatId
        val baseName = session.summary.displayName ?: "Untitled"
        exportLauncher.launch(SafDocumentIO.createSaveAsDocumentIntent(baseName, option.formatId))
    }

    private fun exportSessionToUri(uri: Uri, formatId: String) {
        val session = activeSession ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                withContext(Dispatchers.IO) {
                    val bytes = session.doc.exportToBytes(formatId)
                    SafDocumentIO.writeDocumentBytes(this@MainActivity, uri, bytes)
                }
                pendingSnackbarMessage = "Exported ${formatId.uppercase()}"
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Export failed: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun printActiveSession() {
        val session = activeSession ?: return
        val printManager = getSystemService(PrintManager::class.java)
        if (printManager == null) {
            pendingSnackbarMessage = "Printing service unavailable"
            return
        }
        val docName = session.summary.displayName ?: "Rocx Document"
        val adapter = RocxPrintAdapter(
            doc = session.doc,
            documentName = docName,
            scope = lifecycleScope,
        )
        printManager.print(docName, adapter, null)
    }

    private fun launchPhotoPicker() {
        photoPickerLauncher.launch(
            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
        )
    }

    private fun insertImageFromUri(uri: Uri) {
        val session = activeSession ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                withContext(Dispatchers.IO) {
                    val loaded = SafDocumentIO.readDocumentBytes(
                        context = this@MainActivity,
                        uri = uri,
                        maxBytes = 64L * 1024L * 1024L,
                    )
                    val filename = loaded.metadata.displayName?.takeIf { it.isNotBlank() } ?: "image.png"
                    session.doc.insertImageBytes(loaded.bytes, filename, null)
                }
                refreshSessionAfterMutation(invalidateTiles = true)
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Image insert failed: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun stageSafFileForSandbox(
        uri: Uri,
        subdir: String,
        prefix: String,
        onStaged: (String) -> Unit,
    ) {
        lifecycleScope.launch {
            try {
                val stagedPath = withContext(Dispatchers.IO) {
                    val loaded = SafDocumentIO.readDocumentBytes(this@MainActivity, uri)
                    val ext = loaded.metadata.extensionHint?.takeIf { it.isNotBlank() } ?: "docx"
                    val dir = File(filesDir, subdir).apply { mkdirs() }
                    val file = File(dir, "${prefix}_${System.currentTimeMillis()}.$ext")
                    file.writeBytes(loaded.bytes)
                    file.absolutePath
                }
                onStaged(stagedPath)
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Failed to load selected file: ${t.message}"
            }
        }
    }

    private fun installLicenseFromUri(uri: Uri) {
        val rt = runtime ?: return
        isBusy = true
        lifecycleScope.launch {
            try {
                val message = withContext(Dispatchers.IO) {
                    val loaded = SafDocumentIO.readDocumentBytes(
                        context = this@MainActivity,
                        uri = uri,
                        maxBytes = 1024L * 1024L,
                    )
                    rt.installLicenseBytes(loaded.bytes)
                }
                editionInfoState = withContext(Dispatchers.IO) { rt.editionInfo() }
                aboutInfoLines = withContext(Dispatchers.IO) {
                    runCatching { rt.aboutInfoLines() }.getOrDefault(emptyList())
                }
                aboutLicensePrompt = withContext(Dispatchers.IO) {
                    runCatching { rt.aboutLicensePrompt() }.getOrNull()
                }
                activeSession?.let { sess ->
                    val updatedBadges = withContext(Dispatchers.IO) { rt.statusBadges(sess.doc) }
                    activeSession = sess.copy(badges = updatedBadges)
                }
                pendingSnackbarMessage = message.ifBlank { "License installed" }
            } catch (t: Throwable) {
                pendingSnackbarMessage = "License installation failed: ${t.message}"
            } finally {
                isBusy = false
            }
        }
    }

    private fun applyMdmPolicy(policy: AndroidPolicyConfig) {
        isNetworkBlocked = BuildConfig.IS_AIRGAPPED || policy.blockExternalNetwork
        val rt = runtime ?: return
        lifecycleScope.launch(Dispatchers.IO) {
            runCatching { rt.applyPolicy(policy) }
            val sess = activeSession
            if (sess != null) {
                val refreshed = runCatching { buildRefreshedSessionSnapshot(rt, sess) }.getOrNull()
                if (refreshed != null) {
                    withContext(Dispatchers.Main) {
                        if (activeSession?.doc === sess.doc) {
                            activeSession = refreshed
                        }
                    }
                }
            }
        }
    }

    private fun applyLocaleSelection(rawTag: String) {
        val normalized = runCatching { LocaleSyncHelper.normalizeLanguageTag(rawTag) }.getOrNull() ?: return
        activeLocaleTag = normalized
        val session = activeSession
        if (session == null) {
            LocaleSyncHelper.applyApplicationLocale(this, normalized)
            layoutDirection = LocaleSyncHelper.layoutDirectionForRtl(LocaleSyncHelper.isRtlLanguageTag(normalized))
            return
        }
        val rt = runtime ?: return
        lifecycleScope.launch {
            val nextDirection = withContext(Dispatchers.IO) {
                val dir = LocaleSyncHelper.syncDocumentAndAppLocale(this@MainActivity, session.doc, normalized)
                session.tileManager.invalidate()
                dir
            }
            layoutDirection = nextDirection
            refreshSessionAfterMutation(invalidateTiles = false, runtimeRef = rt)
        }
    }

    private fun updateDarkUi(enabled: Boolean) {
        darkUi = enabled
        getSharedPreferences(UI_PREFS_NAME, MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_DARK_UI, enabled)
            .apply()
    }

    private fun loadDarkUiPreference(): Boolean =
        getSharedPreferences(UI_PREFS_NAME, MODE_PRIVATE).getBoolean(KEY_DARK_UI, false)

    private fun loadWordCountMethodPreference(): String {
        val raw = getSharedPreferences(UI_PREFS_NAME, MODE_PRIVATE)
            .getString(KEY_WORD_COUNT_METHOD, dev.rocx.dialogs.WordCountMethodOption.UAX29.id)
        return dev.rocx.dialogs.WordCountMethodOption.fromId(raw).id
    }

    private fun updateWordCountMethod(methodId: String) {
        val normalized = dev.rocx.dialogs.WordCountMethodOption.fromId(methodId).id
        wordCountMethodId = normalized
        getSharedPreferences(UI_PREFS_NAME, MODE_PRIVATE)
            .edit()
            .putString(KEY_WORD_COUNT_METHOD, normalized)
            .apply()
        val rt = runtime ?: return
        val session = activeSession ?: return
        lifecycleScope.launch {
            runCatching {
                val updated = withContext(Dispatchers.IO) {
                    session.doc.executeCommand(
                        "view.setWordCountMethod",
                        """{"method":"$normalized"}""",
                    )
                    buildRefreshedSessionSnapshot(rt, session)
                }
                activeSession = updated
            }
        }
    }

    private fun updateViewMode(mode: ViewModeOption) {
        val rt = runtime ?: return
        val session = activeSession ?: return
        lifecycleScope.launch {
            try {
                val updated = withContext(Dispatchers.IO) {
                    session.doc.setViewMode(mode.id)
                    session.tileManager.invalidate()
                    buildRefreshedSessionSnapshot(rt, session)
                }
                activeSession = updated
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Failed to switch view mode: ${t.message}"
            }
        }
    }

    private fun updateDarkCanvas(enabled: Boolean) {
        val rt = runtime ?: return
        val session = activeSession ?: return
        lifecycleScope.launch {
            try {
                val updated = withContext(Dispatchers.IO) {
                    session.doc.setDarkCanvas(enabled)
                    session.tileManager.invalidate()
                    buildRefreshedSessionSnapshot(rt, session)
                }
                activeSession = updated
            } catch (t: Throwable) {
                pendingSnackbarMessage = "Failed to update canvas theme: ${t.message}"
            }
        }
    }

    private fun toggleChromeMode() {
        val session = activeSession ?: return
        val nextMode = session.chromeMode.toggled()
        savedChromeMode = nextMode
        toolbarPrefsStore.saveChromeMode(nextMode)
        activeSession = activeSession?.copy(chromeMode = nextMode)
        lifecycleScope.launch {
            withContext(Dispatchers.IO) {
                runCatching {
                    session.doc.executeSlotAction("view.chrome_mode", "\"${nextMode.id}\"")
                }
            }
            refreshChromeAndPaneOnly()
        }
    }

    private fun updateRibbonCollapsed(collapsed: Boolean) {
        savedRibbonCollapsed = collapsed
        toolbarPrefsStore.saveRibbonCollapsed(collapsed)
        activeSession = activeSession?.copy(ribbonCollapsed = collapsed)
    }

    private fun updateCustomQatSlots(ids: List<String>) {
        val session = activeSession ?: return
        val sanitized = toolbarPrefsStore.saveCustomQatSlotIds(ids)
        savedCustomQatSlotIds = sanitized
        lifecycleScope.launch {
            val projected = withContext(Dispatchers.IO) {
                runCatching { session.doc.qatSlotsProjection(sanitized) }.getOrDefault(session.qatSlots)
            }
            if (activeSession?.doc === session.doc) {
                activeSession = activeSession?.copy(
                    customQatSlotIds = sanitized,
                    qatSlots = projected,
                )
            }
        }
    }

    private fun toggleClassicToolbarVisibility(toolbarId: String) {
        hiddenClassicToolbarIds = toolbarPrefsStore.toggleHiddenClassicToolbar(
            hiddenClassicToolbarIds,
            toolbarId,
        )
    }

    private fun selectSidePane(pane: SidePaneKind?) {
        val session = activeSession ?: return
        if (pane == null) {
            activeSession = session.copy(activeSidePane = null, sidePaneSnapshotJson = "{}")
            return
        }
        lifecycleScope.launch {
            val json = withContext(Dispatchers.IO) {
                runCatching { session.doc.sidePaneSnapshotJson(pane.paneId) }.getOrDefault("{}")
            }
            activeSession = activeSession?.copy(
                activeSidePane = pane,
                sidePaneSnapshotJson = json,
            )
        }
    }

    private fun refreshActiveSidePane() {
        val session = activeSession ?: return
        val pane = session.activeSidePane ?: return
        lifecycleScope.launch {
            val json = withContext(Dispatchers.IO) {
                runCatching { session.doc.sidePaneSnapshotJson(pane.paneId) }.getOrDefault("{}")
            }
            activeSession = activeSession?.copy(sidePaneSnapshotJson = json)
        }
    }

    private fun updateWebViewportWidth(widthPt: Double) {
        val rt = runtime ?: return
        val session = activeSession ?: return
        lifecycleScope.launch {
            runCatching {
                val updated = withContext(Dispatchers.IO) {
                    session.doc.setViewportWidthPt(widthPt)
                    session.tileManager.invalidate()
                    buildRefreshedSessionSnapshot(rt, session)
                }
                activeSession = updated
            }
        }
    }

    private fun updateZoomLocal(zoom: Double) {
        val session = activeSession ?: return
        activeSession = session.copy(summary = session.summary.copy(zoom = zoom))
    }

    private fun commitZoomToCore(zoom: Double) {
        val session = activeSession ?: return
        lifecycleScope.launch(Dispatchers.IO) {
            runCatching { session.doc.setZoom(zoom) }
        }
    }

    private fun handleTapSelect(
        pageIndex: Int,
        xPt: Double,
        yPt: Double,
        tapCount: Int,
        extendSelection: Boolean,
    ) {
        val session = activeSession ?: return
        lifecycleScope.launch {
            val nextSelection = withContext(Dispatchers.IO) {
                runCatching {
                    session.doc.tapSelect(
                        pageIndex = pageIndex.toUInt(),
                        xPt = xPt,
                        yPt = yPt,
                        tapCount = tapCount.coerceIn(1, 3).toUInt(),
                        extendSelection = extendSelection,
                    )
                }.getOrNull()
            } ?: return@launch
            activeSession = activeSession?.copy(selectionState = nextSelection)
            refreshChromeAndPaneOnly()
        }
    }

    private fun handleDragSelection(
        isStartHandle: Boolean,
        pageIndex: Int,
        xPt: Double,
        yPt: Double,
    ) {
        val session = activeSession ?: return
        dragHandleJob?.cancel()
        dragHandleJob = lifecycleScope.launch {
            val nextSelection = withContext(Dispatchers.IO) {
                runCatching {
                    session.doc.dragSelectionHandle(
                        isStartHandle = isStartHandle,
                        pageIndex = pageIndex.toUInt(),
                        xPt = xPt,
                        yPt = yPt,
                    )
                }.getOrNull()
            } ?: return@launch
            activeSession = activeSession?.copy(selectionState = nextSelection)
        }
    }

    private fun openContextMenuAt(
        pageIndex: Int,
        xPt: Double,
        yPt: Double,
        screenAnchorPx: Offset,
    ) {
        val session = activeSession ?: return
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                val json = runCatching {
                    session.doc.contextMenuJson(pageIndex.toUInt(), xPt, yPt)
                }.getOrNull()
                val sel = runCatching { session.doc.selectionState() }.getOrNull()
                ContextMenuSnapshotParser.parseOrNull(json) to sel
            }
            val parsed = result.first ?: return@launch
            val sel = result.second
            if (sel != null) {
                activeSession = activeSession?.copy(selectionState = sel)
            }
            contextMenuSnapshot = parsed
            contextMenuAnchorPx = screenAnchorPx
            refreshChromeAndPaneOnly()
        }
    }

    private fun dismissContextMenu() {
        contextMenuSnapshot = null
        contextMenuAnchorPx = null
    }

    private fun executeDocumentCommand(commandId: String, paramsJson: String) {
        val session = activeSession ?: return
        lifecycleScope.launch {
            runCatching {
                withContext(Dispatchers.IO) {
                    session.doc.executeCommand(commandId, paramsJson)
                }
                refreshSessionAfterMutation(invalidateTiles = true)
            }.onFailure { err ->
                pendingSnackbarMessage = "Command failed: ${err.message}"
            }
        }
    }

    private fun executeChromeSlotAction(slotId: String, paramsJson: String?) {
        val session = activeSession ?: return
        lifecycleScope.launch {
            runCatching {
                withContext(Dispatchers.IO) {
                    session.doc.executeSlotAction(slotId, paramsJson)
                }
                refreshSessionAfterMutation(invalidateTiles = true)
            }.onFailure { err ->
                pendingSnackbarMessage = "Action failed: ${err.message}"
            }
        }
    }

    private fun handleDocumentInputUpdated(
        state: AndroidSelectionState,
        contentMutated: Boolean,
    ) {
        val session = activeSession ?: return
        activeSession = session.copy(selectionState = state)
        if (contentMutated) {
            refreshSessionAfterMutation(invalidateTiles = true)
        } else {
            refreshChromeAndPaneOnly()
        }
    }

    private fun refreshChromeAndPaneOnly() {
        val session = activeSession ?: return
        lifecycleScope.launch {
            val refreshed = withContext(Dispatchers.IO) {
                val ribbon = runCatching { session.doc.ribbonProjection() }.getOrDefault(session.ribbonTabs)
                val menus = runCatching { session.doc.classicMenusProjection() }.getOrDefault(session.classicMenus)
                val toolbars = runCatching { session.doc.classicToolbarsProjection() }.getOrDefault(session.classicToolbars)
                val qat = runCatching { session.doc.qatSlotsProjection(session.customQatSlotIds) }.getOrDefault(session.qatSlots)
                val paneJson = session.activeSidePane?.let { pane ->
                    runCatching { session.doc.sidePaneSnapshotJson(pane.paneId) }.getOrDefault(session.sidePaneSnapshotJson)
                } ?: session.sidePaneSnapshotJson
                session.copy(
                    ribbonTabs = ribbon,
                    classicMenus = menus,
                    classicToolbars = toolbars,
                    qatSlots = qat,
                    sidePaneSnapshotJson = paneJson,
                )
            }
            if (activeSession?.doc === session.doc) {
                activeSession = refreshed
            }
        }
    }

    private fun refreshSessionAfterMutation(
        invalidateTiles: Boolean,
        runtimeRef: AndroidAppRuntime? = runtime,
    ) {
        val rt = runtimeRef ?: return
        val session = activeSession ?: return
        lifecycleScope.launch {
            val updated = withContext(Dispatchers.IO) {
                if (invalidateTiles) {
                    session.tileManager.invalidate()
                }
                buildRefreshedSessionSnapshot(rt, session)
            }
            if (activeSession?.doc === session.doc) {
                activeSession = updated
                documentMutationTick += 1L
            }
        }
    }

    private fun buildRefreshedSessionSnapshot(
        rt: AndroidAppRuntime,
        session: ActiveDocumentSession,
    ): ActiveDocumentSession {
        val doc = session.doc
        val summary = doc.summary()
        val pages = doc.pageMetrics()
        val badges = rt.statusBadges(doc)
        val selection = runCatching { doc.selectionState() }.getOrNull()
        val ribbon = runCatching { doc.ribbonProjection() }.getOrDefault(emptyList())
        val menus = runCatching { doc.classicMenusProjection() }.getOrDefault(emptyList())
        val toolbars = runCatching { doc.classicToolbarsProjection() }.getOrDefault(emptyList())
        val qat = runCatching { doc.qatSlotsProjection(session.customQatSlotIds) }.getOrDefault(emptyList())
        val paneJson = session.activeSidePane?.let { pane ->
            runCatching { doc.sidePaneSnapshotJson(pane.paneId) }.getOrDefault("{}")
        } ?: "{}"
        return session.copy(
            summary = summary,
            pages = pages,
            badges = badges,
            selectionState = selection,
            ribbonTabs = ribbon,
            classicMenus = menus,
            classicToolbars = toolbars,
            qatSlots = qat,
            sidePaneSnapshotJson = paneJson,
        )
    }

    private fun buildActiveSession(
        rt: AndroidAppRuntime,
        doc: AndroidDocumentHandle,
        sourceUri: Uri?,
    ): ActiveDocumentSession {
        val isRtl = runCatching { doc.setLocale(activeLocaleTag) }.getOrDefault(false)
        layoutDirection = LocaleSyncHelper.layoutDirectionForRtl(isRtl)
        val chromeMode = savedChromeMode
        val ribbonCollapsed = savedRibbonCollapsed
        val customQat = savedCustomQatSlotIds
        runCatching {
            doc.executeSlotAction("view.chrome_mode", "\"${chromeMode.id}\"")
        }
        runCatching {
            doc.executeCommand(
                "view.setWordCountMethod",
                """{"method":"$wordCountMethodId"}""",
            )
        }
        val summary = doc.summary()
        val pages = doc.pageMetrics()
        val badges = rt.statusBadges(doc)
        val selection = runCatching { doc.selectionState() }.getOrNull()
        val ribbon = runCatching { doc.ribbonProjection() }.getOrDefault(emptyList())
        val menus = runCatching { doc.classicMenusProjection() }.getOrDefault(emptyList())
        val toolbars = runCatching { doc.classicToolbarsProjection() }.getOrDefault(emptyList())
        val qat = runCatching { doc.qatSlotsProjection(customQat) }.getOrDefault(emptyList())
        val tileManager = TileManager(doc = doc)
        return ActiveDocumentSession(
            doc = doc,
            tileManager = tileManager,
            sourceUri = sourceUri,
            summary = summary,
            pages = pages,
            badges = badges,
            selectionState = selection,
            chromeMode = chromeMode,
            ribbonTabs = ribbon,
            classicMenus = menus,
            classicToolbars = toolbars,
            qatSlots = qat,
            customQatSlotIds = customQat,
            ribbonCollapsed = ribbonCollapsed,
        )
    }

    private fun replaceActiveSession(next: ActiveDocumentSession) {
        closeActiveSession()
        activeSession = next
        documentMutationTick += 1L
    }

    private fun closeActiveSession() {
        dragHandleJob?.cancel()
        dismissContextMenu()
        val prev = activeSession
        activeSession = null
        prev?.tileManager?.close()
        prev?.doc?.close()
    }

    private companion object {
        private const val AUTO_RECOVER_INTERVAL_MS = 30_000L
        private const val UI_PREFS_NAME = "rocx_ui_prefs"
        private const val KEY_DARK_UI = "dark_ui"
        private const val KEY_WORD_COUNT_METHOD = "word_count_method"
    }
}
