package dev.rocx.ui

import dev.rocx.BackNavigationAction
import dev.rocx.BackNavigationPolicy
import dev.rocx.RecoveryStartupPlanner
import dev.rocx.dialogs.ActiveTabletDialog
import dev.rocx.input.ClipboardModeHelper
import dev.rocx.panes.SidePaneKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.rocx_android.AndroidChromeSlot
import uniffi.rocx_android.AndroidRibbonGroup
import uniffi.rocx_android.AndroidRibbonTab

class WorkspaceIntegrationTest {
    @Test
    fun discardOnlyTargetsTheConfirmedSnapshotEvenForSimilarDrafts() {
        val first = uniffi.rocx_android.AndroidRecoverableDraft("draft1", "Letter", 3uL, 4uL, 100uL)
        val second = first.copy(documentId = "draft2")
        assertEquals("draft1", RecoveryStartupPlanner.verifiedDiscardTarget(first, listOf(second, first)))
        assertNull(RecoveryStartupPlanner.verifiedDiscardTarget(first, listOf(second)))
        assertNull(RecoveryStartupPlanner.verifiedDiscardTarget(first, listOf(first.copy(generation = 5uL))))
    }


    @Test
    fun workspaceActionRouterRoutesSlotsDialogsSidePanesAndCommands() {
        assertEquals(
            WorkspaceUiAction.OpenDocumentPicker,
            WorkspaceActionRouter.routeSlotClick("file.open", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.SaveDocument,
            WorkspaceActionRouter.routeSlotClick("file.save", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.ExportDocument(ExportFormatOption.Pdf),
            WorkspaceActionRouter.routeSlotClick("file.exportPdf", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.ToggleChromeMode,
            WorkspaceActionRouter.routeSlotClick("view.chrome_mode", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.ToggleDarkCanvas(true),
            WorkspaceActionRouter.routeSlotClick("view.darkCanvas", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.ToggleDarkUi(true),
            WorkspaceActionRouter.routeSlotClick("view.darkUi", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.LaunchPhotoPicker,
            WorkspaceActionRouter.routeSlotClick("insert.image", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.ClipboardCut,
            WorkspaceActionRouter.routeSlotClick("edit.cut", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.ClipboardPaste(ClipboardModeHelper.PLAIN_TEXT),
            WorkspaceActionRouter.routeSlotClick("edit.pastePlain", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )

        // Side pane toggling opens when inactive and closes when already active
        assertEquals(
            WorkspaceUiAction.SetSidePane(SidePaneKind.NAVIGATION),
            WorkspaceActionRouter.routeSlotClick("view.navigationPane", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.SetSidePane(null),
            WorkspaceActionRouter.routeSlotClick(
                "view.navigationPane",
                SidePaneKind.NAVIGATION,
                ribbonCollapsed = false,
                darkCanvas = false,
                darkUi = false,
            ),
        )
        assertEquals(
            WorkspaceUiAction.SetSidePane(SidePaneKind.STYLE_INSPECTOR),
            WorkspaceActionRouter.routeSlotClick("styles.inspector", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )

        // Dialog routing via DialogSlotRouter
        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.FindReplace(replaceMode = true)),
            WorkspaceActionRouter.routeSlotClick("edit.replace", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.About),
            WorkspaceActionRouter.routeSlotClick("help.about", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )

        // Direct command slot fallback
        assertEquals(
            WorkspaceUiAction.ExecuteSlot("text.bold"),
            WorkspaceActionRouter.routeSlotClick("text.bold", null, ribbonCollapsed = false, darkCanvas = false, darkUi = false),
        )
    }

    @Test
    fun workspaceActionRouterRoutesHardwareUiActionsBadgesAndFloatingFormats() {
        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.FindReplace(replaceMode = false)),
            WorkspaceActionRouter.routeUiAction("ui.openFind"),
        )
        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.FindReplace(replaceMode = true)),
            WorkspaceActionRouter.routeUiAction("ui.openReplace"),
        )
        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.GoTo),
            WorkspaceActionRouter.routeUiAction("ui.openGoTo"),
        )
        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.Settings),
            WorkspaceActionRouter.routeUiAction("ui.openSettings"),
        )
        assertEquals(
            WorkspaceUiAction.CancelIme,
            WorkspaceActionRouter.routeUiAction("ime.cancel"),
        )
        assertEquals(
            WorkspaceUiAction.ShowKeytipsHint,
            WorkspaceActionRouter.routeUiAction("alt.keytips"),
        )
        assertNull(WorkspaceActionRouter.routeUiAction("unknown.ui.action"))

        assertEquals(
            WorkspaceUiAction.OpenDialog(ActiveTabletDialog.About),
            WorkspaceActionRouter.routeBadgeAction("help.about"),
        )
        assertEquals(
            WorkspaceUiAction.SetSidePane(SidePaneKind.REVIEWING),
            WorkspaceActionRouter.routeBadgeAction("reviewing"),
        )
        assertNull(WorkspaceActionRouter.routeBadgeAction(null))

        val tabs = listOf(
            AndroidRibbonTab(
                id = "home",
                label = "Home",
                contextual = false,
                visible = true,
                groups = listOf(
                    AndroidRibbonGroup(
                        id = "font",
                        label = "Font",
                        slots = listOf(
                            AndroidChromeSlot("text.bold", "Bold", true, true, "toggle", "command", "Ctrl+B"),
                            AndroidChromeSlot("text.italic", "Italic", true, false, "toggle", "command", "Ctrl+I"),
                            AndroidChromeSlot("text.underline", "Underline", true, true, "toggle", "command", "Ctrl+U"),
                        ),
                    ),
                ),
            ),
        )
        assertEquals(
            setOf("text.bold", "text.underline"),
            WorkspaceActionRouter.computeActiveFloatingFormats(tabs),
        )
    }

    @Test
    fun backNavigationPolicyAndStartupRecoveryPlannerFollowPriorityRules() {
        assertEquals(
            BackNavigationAction.DISMISS_DIALOG,
            BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = true,
                hasContextMenu = true,
                hasActiveSidePane = true,
                hasActiveSession = true,
                isSessionDirty = true,
            ),
        )
        assertEquals(
            BackNavigationAction.DISMISS_CONTEXT_MENU,
            BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = false,
                hasContextMenu = true,
                hasActiveSidePane = true,
                hasActiveSession = true,
                isSessionDirty = true,
            ),
        )
        assertEquals(
            BackNavigationAction.CLOSE_SIDE_PANE,
            BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = false,
                hasContextMenu = false,
                hasActiveSidePane = true,
                hasActiveSession = true,
                isSessionDirty = true,
            ),
        )
        assertEquals(
            BackNavigationAction.PROMPT_UNSAVED_CHANGES,
            BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = false,
                hasContextMenu = false,
                hasActiveSidePane = false,
                hasActiveSession = true,
                isSessionDirty = true,
            ),
        )
        assertEquals(
            BackNavigationAction.CLOSE_SESSION,
            BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = false,
                hasContextMenu = false,
                hasActiveSidePane = false,
                hasActiveSession = true,
                isSessionDirty = false,
            ),
        )
        assertEquals(
            BackNavigationAction.PASS_TO_SYSTEM,
            BackNavigationPolicy.resolveBackAction(
                hasActiveDialog = false,
                hasContextMenu = false,
                hasActiveSidePane = false,
                hasActiveSession = false,
                isSessionDirty = false,
            ),
        )

        assertTrue(RecoveryStartupPlanner.shouldPromptOnStartup(draftCount = 2, hasActiveSession = false, hasActiveDialog = false))
        assertFalse(RecoveryStartupPlanner.shouldPromptOnStartup(draftCount = 0, hasActiveSession = false, hasActiveDialog = false))
        assertFalse(RecoveryStartupPlanner.shouldPromptOnStartup(draftCount = 1, hasActiveSession = true, hasActiveDialog = false))
        assertFalse(RecoveryStartupPlanner.shouldPromptOnStartup(draftCount = 1, hasActiveSession = false, hasActiveDialog = true))
    }
}
