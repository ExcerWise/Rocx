package dev.rocx.chrome

import dev.rocx.panes.SidePaneKind
import dev.rocx.panes.SidePaneSnapshotParser
import dev.rocx.panes.jsonQuote
import dev.rocx.ui.CommonControlsDefaults
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.rocx_android.AndroidChromeSlot

class AdaptiveChromeTest {
    @Test
    fun classifyWindowWidthDpMapsAllTabletAndSplitScreenBreakpoints() {
        assertEquals(TabletLayoutClass.COMPACT_SPLIT, classifyWindowWidthDp(0))
        assertEquals(TabletLayoutClass.COMPACT_SPLIT, classifyWindowWidthDp(520))
        assertEquals(TabletLayoutClass.COMPACT_SPLIT, classifyWindowWidthDp(599))

        assertEquals(TabletLayoutClass.TABLET_MEDIUM, classifyWindowWidthDp(600))
        assertEquals(TabletLayoutClass.TABLET_MEDIUM, classifyWindowWidthDp(720))
        assertEquals(TabletLayoutClass.TABLET_MEDIUM, classifyWindowWidthDp(839))

        assertEquals(TabletLayoutClass.TABLET_EXPANDED, classifyWindowWidthDp(840))
        assertEquals(TabletLayoutClass.TABLET_EXPANDED, classifyWindowWidthDp(1280))
    }

    @Test
    fun sidePaneKindCoversAllEightPaneIds() {
        val expectedPaneIds = setOf(
            "navigation",
            "styles",
            "style_inspector",
            "comments",
            "reviewing",
            "version_history",
            "image_settings",
            "table_settings",
        )
        val actualPaneIds = SidePaneKind.entries.map { it.paneId }.toSet()
        assertEquals(8, SidePaneKind.entries.size)
        assertEquals(expectedPaneIds, actualPaneIds)

        expectedPaneIds.forEach { paneId ->
            assertEquals(paneId, SidePaneKind.fromPaneId(paneId)?.paneId)
            assertEquals(paneId, SidePaneKind.fromPaneId(" ${paneId.uppercase()} ")?.paneId)
        }
        assertNull(SidePaneKind.fromPaneId("unknown_pane"))
    }

    @Test
    fun chromeModeAndQatSlotRegistryStateLogic() {
        assertEquals(ChromeMode.RIBBON, ChromeMode.fromId("ribbon"))
        assertEquals(ChromeMode.CLASSIC, ChromeMode.fromId("CLASSIC"))
        assertEquals(ChromeMode.RIBBON, ChromeMode.fromId("invalid"))

        assertEquals(ChromeMode.CLASSIC, ChromeMode.RIBBON.toggled())
        assertEquals(ChromeMode.RIBBON, ChromeMode.CLASSIC.toggled())

        val sanitized = QatSlotRegistry.sanitize(
            listOf("text.bold", "unknown.slot", "text.bold", " file.save "),
        )
        assertEquals(listOf("text.bold", "file.save"), sanitized)

        // Adding and removing slots preserves at least one slot.
        val added = QatSlotRegistry.toggleSlot(listOf("file.save"), "edit.undo")
        assertEquals(listOf("file.save", "edit.undo"), added)
        val removed = QatSlotRegistry.toggleSlot(added, "file.save")
        assertEquals(listOf("edit.undo"), removed)
        val cannotRemoveLast = QatSlotRegistry.toggleSlot(removed, "edit.undo")
        assertEquals(listOf("edit.undo"), cannotRemoveLast)
    }

    @Test
    fun slotDispatchClassifierRoutesDialogsFilePickersAppActionsAndCommands() {
        fun slot(id: String, dispatchKind: String) = AndroidChromeSlot(
            id = id,
            label = id,
            enabled = true,
            checked = false,
            shape = "icon",
            dispatchKind = dispatchKind,
            shortcut = null,
        )

        assertEquals(SlotRouteTarget.DIALOG, classifySlotDispatch(slot("styles.inspector", "dialog")))
        assertEquals(SlotRouteTarget.FILE_PICKER, classifySlotDispatch(slot("file.open", "load")))
        assertEquals(SlotRouteTarget.FILE_PICKER, classifySlotDispatch(slot("file.save", "save")))
        assertEquals(SlotRouteTarget.FILE_PICKER, classifySlotDispatch(slot("file.exportPdf", "export")))
        assertEquals(SlotRouteTarget.FILE_PICKER, classifySlotDispatch(slot("insert.image", "file_picker")))
        assertEquals(SlotRouteTarget.APP_ACTION, classifySlotDispatch(slot("view.chrome_mode", "mode_toggle")))
        assertEquals(SlotRouteTarget.APP_ACTION, classifySlotDispatch(slot("app.theme", "app_action")))
        assertEquals(SlotRouteTarget.COMMAND, classifySlotDispatch(slot("text.bold", "command")))
        assertEquals(SlotRouteTarget.COMMAND, classifySlotDispatch(slot("font.size", "value")))
    }

    @Test
    fun ascenderSafeLineHeightEnforcesMinimumMultiplier() {
        assertEquals(19f, CommonControlsDefaults.computeSafeLineHeightSp(14f, null))
        assertEquals(24f, CommonControlsDefaults.computeSafeLineHeightSp(14f, 24f))
        assertEquals(17f, CommonControlsDefaults.computeSafeLineHeightSp(12f, 12f))
    }

    @Test
    fun parsesAllEightSidePaneSnapshotsAccurately() {
        val nav = SidePaneSnapshotParser.parseNavigation(
            """
            {
              "paneId": "navigation",
              "totalPages": 12,
              "headings": [
                {"title": "Intro \"Scope\"", "level": 1, "pageIndex": 0, "pageNumber": 1, "targetParagraphId": 42},
                {"title": "Details", "level": 2, "pageIndex": 3, "pageNumber": 4, "targetParagraphId": 99}
              ]
            }
            """.trimIndent(),
        )
        assertEquals(12, nav.totalPages)
        assertEquals(2, nav.headings.size)
        assertEquals("Intro \"Scope\"", nav.headings[0].title)
        assertEquals(42L, nav.headings[0].targetParagraphId)
        assertEquals(4, nav.headings[1].pageNumber)

        val styles = SidePaneSnapshotParser.parseStyles(
            """
            {
              "paneId": "styles",
              "activeParagraphStyleId": "Heading1",
              "activeCharacterStyleId": "Emphasis",
              "styles": [
                {"styleId": "Normal", "name": "Normal", "kind": "paragraph"},
                {"style_id": "Emphasis", "name": "Emphasis", "kind": "character"}
              ]
            }
            """.trimIndent(),
        )
        assertEquals("Heading1", styles.activeParagraphStyleId)
        assertEquals("Emphasis", styles.activeCharacterStyleId)
        assertEquals(2, styles.styles.size)
        assertEquals("Emphasis", styles.styles[1].styleId)

        val inspector = SidePaneSnapshotParser.parseStyleInspector(
            """
            {
              "paneId": "style_inspector",
              "paragraphStyleId": "CustomNote",
              "paragraphStyleName": "Custom Note",
              "characterStyleId": null,
              "inheritanceChain": ["Normal", "Custom Note"],
              "directParagraphOverrides": ["jc=center"],
              "directRunOverrides": ["b"],
              "hasDirectFormatting": true
            }
            """.trimIndent(),
        )
        assertEquals("CustomNote", inspector.paragraphStyleId)
        assertEquals("Custom Note", inspector.paragraphStyleName)
        assertNull(inspector.characterStyleId)
        assertEquals(listOf("Normal", "Custom Note"), inspector.inheritanceChain)
        assertTrue(inspector.hasDirectFormatting)

        val comments = SidePaneSnapshotParser.parseComments(
            """
            {
              "paneId": "comments",
              "activeCommentId": "c1",
              "showComments": true,
              "canAddComment": true,
              "threads": [
                {
                  "id": "c1",
                  "author": "Alice",
                  "date": "2026-01-15T10:00:00Z",
                  "text": "Clarify section 2",
                  "resolved": false,
                  "anchorPage": 2,
                  "replies": [
                    {"id": "r1", "author": "Bob", "date": "2026-01-15T11:00:00Z", "text": "Updated."}
                  ]
                }
              ]
            }
            """.trimIndent(),
        )
        assertEquals("c1", comments.activeCommentId)
        assertTrue(comments.canAddComment)
        assertEquals(1, comments.threads.size)
        assertEquals(2, comments.threads[0].anchorPage)
        assertEquals("Updated.", comments.threads[0].replies[0].text)

        val reviewing = SidePaneSnapshotParser.parseReviewing(
            """
            {
              "paneId": "reviewing",
              "trackChanges": true,
              "markupMode": "allMarkup",
              "showInsertionsAndDeletions": true,
              "showFormatting": false,
              "showComments": true,
              "groups": [
                {
                  "groupId": 7,
                  "kind": "insertion",
                  "author": "Alice",
                  "date": "2026-01-15T12:00:00Z",
                  "locked": false,
                  "atomCount": 3,
                  "summary": "Added paragraph"
                }
              ]
            }
            """.trimIndent(),
        )
        assertTrue(reviewing.trackChanges)
        assertEquals("allMarkup", reviewing.markupMode)
        assertFalse(reviewing.showFormatting)
        assertEquals(7L, reviewing.groups[0].groupId)
        assertEquals(3, reviewing.groups[0].atomCount)

        val versions = SidePaneSnapshotParser.parseVersionHistory(
            """
            {
              "paneId": "version_history",
              "hasVersionStore": true,
              "canSaveNamed": true,
              "canRestoreIntoCurrent": false,
              "disabledReason": null,
              "versions": [
                {
                  "versionId": "v1",
                  "kind": "named",
                  "pinned": true,
                  "label": "Draft 1",
                  "author": "Alice",
                  "createdEpochSecs": 1700000000,
                  "byteLen": 8192
                }
              ]
            }
            """.trimIndent(),
        )
        assertTrue(versions.hasVersionStore)
        assertTrue(versions.canSaveNamed)
        assertFalse(versions.canRestoreIntoCurrent)
        assertEquals("Draft 1", versions.versions[0].label)
        assertTrue(versions.versions[0].pinned)

        val image = SidePaneSnapshotParser.parseImageSettings(
            """
            {
              "paneId": "image_settings",
              "hasSelection": true,
              "drawingId": 101,
              "widthEmu": 914400,
              "heightEmu": 457200,
              "wrapStyle": "square",
              "rotation60k": 5400000,
              "flipH": true,
              "flipV": false,
              "opacityPct": 85,
              "crop": {"left": 1000, "top": 0, "right": 2000, "bottom": 500},
              "altText": "Architecture chart",
              "decorative": false
            }
            """.trimIndent(),
        )
        assertTrue(image.hasSelection)
        assertEquals(101L, image.drawingId)
        assertEquals("square", image.wrapStyle)
        assertEquals(85, image.opacityPct)
        assertEquals(2000, image.crop.right)
        assertEquals("Architecture chart", image.altText)

        val table = SidePaneSnapshotParser.parseTableSettings(
            """
            {
              "paneId": "table_settings",
              "hasSelection": true,
              "tableId": 55,
              "rowId": 56,
              "cellId": 57,
              "colIndex": 1,
              "colCount": 4,
              "styleId": "TableGrid",
              "autoFit": false,
              "rowHeightTwips": 720,
              "colWidthTwips": 2400,
              "repeatHeaderRow": true,
              "cellVAlign": "center",
              "cellFillHex": "EEF2FF",
              "tableStyles": [
                {"styleId": "TableGrid", "name": "Table Grid"}
              ]
            }
            """.trimIndent(),
        )
        assertTrue(table.hasSelection)
        assertEquals(55L, table.tableId)
        assertEquals(1, table.colIndex)
        assertEquals(4, table.colCount)
        assertFalse(table.autoFit)
        assertTrue(table.repeatHeaderRow)
        assertEquals("center", table.cellVAlign)
        assertEquals("Table Grid", table.tableStyles[0].name)
    }

    @Test
    fun handlesUnselectedAndMalformedSidePaneSnapshotsGracefully() {
        assertFalse(SidePaneSnapshotParser.parseImageSettings("""{"hasSelection":false}""").hasSelection)
        assertFalse(SidePaneSnapshotParser.parseTableSettings("""{"hasSelection":false}""").hasSelection)
        assertTrue(SidePaneSnapshotParser.parseNavigation("not-json").headings.isEmpty())
        assertEquals("\"line1\\n\\\"quoted\\\"\"", jsonQuote("line1\n\"quoted\""))
        assertEquals(StatusViewMode.PrintPreview, StatusViewMode.fromId("print_preview"))
    }
}
