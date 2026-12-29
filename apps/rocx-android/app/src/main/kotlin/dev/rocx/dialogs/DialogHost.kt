package dev.rocx.dialogs

import androidx.compose.runtime.Composable
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidEditionLicensePrompt

/**
 * Top-level Material 3 modal dialog host routing [activeDialog] to its Formatting,
 * Objects & Tables, or Tools & Review dialog UI and dispatching commands to [doc].
 */
@Composable
fun DialogHost(
    activeDialog: ActiveTabletDialog?,
    doc: AndroidDocumentHandle?,
    state: DialogHostState,
    callbacks: DialogHostCallbacks = DialogHostCallbacks(),
    onOpenDialog: (ActiveTabletDialog) -> Unit = {},
    onDocumentMutated: () -> Unit = {},
    aboutInfoLines: List<String> = emptyList(),
    aboutLicensePrompt: AndroidEditionLicensePrompt? = null,
    isExternalNetworkBlocked: Boolean = false,
    onDismiss: () -> Unit,
) {
    if (activeDialog == null) return

    val dispatcher: CommandDispatcher = { commandId, paramsJson ->
        if (doc == null) {
            Result.failure(IllegalStateException("No active document session"))
        } else {
            withContext(Dispatchers.IO) {
                runCatching {
                    val outcome = doc.executeCommand(commandId, paramsJson)
                    if (commandId != "section.readPageSetup" && commandId != "privacy.auditMetadata" && commandId != "redact.listMarks") onDocumentMutated()
                    outcome
                }
            }
        }
    }

    DialogHost(
        activeDialog = activeDialog,
        state = state,
        callbacks = callbacks,
        dispatchCommand = dispatcher,
        onOpenDialog = onOpenDialog,
        aboutInfoLines = aboutInfoLines,
        aboutLicensePrompt = aboutLicensePrompt,
        isExternalNetworkBlocked = isExternalNetworkBlocked,
        onDismiss = onDismiss,
    )
}

/**
 * Decoupled [DialogHost] overload accepting an arbitrary [CommandDispatcher] for previews and tests.
 */
@Composable
fun DialogHost(
    activeDialog: ActiveTabletDialog?,
    state: DialogHostState,
    callbacks: DialogHostCallbacks = DialogHostCallbacks(),
    dispatchCommand: CommandDispatcher,
    onOpenDialog: (ActiveTabletDialog) -> Unit = {},
    aboutInfoLines: List<String> = emptyList(),
    aboutLicensePrompt: AndroidEditionLicensePrompt? = null,
    isExternalNetworkBlocked: Boolean = false,
    onDismiss: () -> Unit,
) {
    if (activeDialog == null) return

    when (activeDialog) {
        is ActiveTabletDialog.Font,
        is ActiveTabletDialog.Paragraph,
        is ActiveTabletDialog.Tabs,
        is ActiveTabletDialog.BordersAndShading,
        is ActiveTabletDialog.PageSetup,
        is ActiveTabletDialog.PageBorders,
        is ActiveTabletDialog.StylesManager,
        is ActiveTabletDialog.NewOrModifyStyle,
        is ActiveTabletDialog.TableStyle,
        is ActiveTabletDialog.MultilevelList,
        is ActiveTabletDialog.DropCap,
        is ActiveTabletDialog.LineNumbers,
        -> FormattingDialogContent(
            dialog = activeDialog,
            state = state,
            dispatchCommand = dispatchCommand,
            onOpenDialog = onOpenDialog,
            onDismiss = onDismiss,
        )

        is ActiveTabletDialog.InsertTable,
        is ActiveTabletDialog.TableProperties,
        is ActiveTabletDialog.TableFormula,
        is ActiveTabletDialog.TableSort,
        is ActiveTabletDialog.SplitCell,
        is ActiveTabletDialog.ConvertTextTable,
        is ActiveTabletDialog.ImageProperties,
        is ActiveTabletDialog.ImageCrop,
        is ActiveTabletDialog.ImageResize,
        is ActiveTabletDialog.Hyperlink,
        is ActiveTabletDialog.Bookmark,
        is ActiveTabletDialog.Equation,
        is ActiveTabletDialog.InsertSymbol,
        is ActiveTabletDialog.Watermark,
        -> ObjectTableDialogContent(
            dialog = activeDialog,
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )

        is ActiveTabletDialog.ZoteroCitation,
        is ActiveTabletDialog.ZoteroPrefs,
        is ActiveTabletDialog.ZoteroUnlinkConfirm,
        is ActiveTabletDialog.ZoteroSettings,
        -> ZoteroDialogContent(
            dialog = activeDialog,
            dispatchCommand = dispatchCommand,
            onOpenDialog = onOpenDialog,
            isExternalNetworkBlocked = isExternalNetworkBlocked,
            onDismiss = onDismiss,
        )

        is ActiveTabletDialog.FindReplace,
        is ActiveTabletDialog.GoTo,
        is ActiveTabletDialog.WordCount,
        is ActiveTabletDialog.SpellingAndProofing,
        is ActiveTabletDialog.LanguageAndLocale,
        is ActiveTabletDialog.ComplianceCheck,
        is ActiveTabletDialog.CompareDocuments,
        is ActiveTabletDialog.MasterDocumentWizard,
        is ActiveTabletDialog.RedactionAndPrivacy,
        is ActiveTabletDialog.ProtectDocument,
        is ActiveTabletDialog.SaveNamedVersion,
        is ActiveTabletDialog.LossWarning,
        is ActiveTabletDialog.DocumentProperties,
        is ActiveTabletDialog.Settings,
        is ActiveTabletDialog.About,
        is ActiveTabletDialog.RecoveryPrompt,
        is ActiveTabletDialog.UnsavedChangesPrompt,
        -> ToolsReviewDialogContent(
            dialog = activeDialog,
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            aboutInfoLines = aboutInfoLines,
            aboutLicensePrompt = aboutLicensePrompt,
            isExternalNetworkBlocked = isExternalNetworkBlocked,
            onDismiss = onDismiss,
        )
    }
}
