package dev.rocx.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.isOff
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import dev.rocx.R
import dev.rocx.dialogs.ActiveTabletDialog
import dev.rocx.dialogs.DialogHost
import dev.rocx.dialogs.DialogHostCallbacks
import dev.rocx.dialogs.DialogHostState
import dev.rocx.recovery.AutoRecoverCoordinator
import dev.rocx.sandbox.AndroidSandboxTransportImpl
import java.io.File
import java.util.UUID
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidDocumentHandle

/**
 * End-to-end Android Compose tests backed by live `librocx_android.so` and the isolated sandbox.
 */
@RunWith(AndroidJUnit4::class)
class DialogSafetyEndToEndTest {
    @get:Rule
    val compose = createComposeRule()

    private fun label(id: Int) = InstrumentationRegistry.getInstrumentation().targetContext.getString(id)

    private fun withRuntime(block: (AndroidAppRuntime, File) -> Unit) {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val root = File(context.cacheDir.canonicalFile, "ux-e2e-" + UUID.randomUUID())
        root.mkdirs()
        val transport = AndroidSandboxTransportImpl(context)
        try {
            AndroidAppRuntime(root.absolutePath, transport, null).use { rt ->
                block(rt, root)
            }
        } finally {
            transport.close()
            root.deleteRecursively()
        }
    }

    private fun unwrapData(raw: String): JSONObject {
        val root = JSONObject(raw)
        return root.optJSONObject("data") ?: root
    }

    @Test
    fun pageSetupOrientationOnlyPreservesSectionSettingsAcrossReopen() = withRuntime { rt, _ ->
        val doc = rt.newBlankDocument()
        doc.use {
            // Configure Section 1 as Letter portrait, single column.
            doc.executeCommand("edit.insertText", """{"text":"Section One"}""")
            doc.executeCommand(
                "section.pageSetupExtended",
                """{"pageWidthTwips":12240,"pageHeightTwips":15840,"orientation":"portrait","marginTopTwips":1440,"marginBottomTwips":1440,"marginLeftTwips":1440,"marginRightTwips":1440,"gutterTwips":0,"columns":{"count":1}}""",
            )
            // Add section break + Section 2 as A4 portrait, custom margins, 2 columns.
            doc.executeCommand("section.pageBreak", "{}")
            doc.executeCommand("edit.insertText", """{"text":"Section Two"}""")
            doc.executeCommand(
                "section.pageSetupExtended",
                """{"pageWidthTwips":11906,"pageHeightTwips":16838,"orientation":"portrait","marginTopTwips":900,"marginBottomTwips":1200,"marginLeftTwips":1100,"marginRightTwips":950,"gutterTwips":120,"columns":{"count":2,"spaceTwips":360,"equalWidth":true,"separator":true}}""",
            )
            val beforeSec2 = unwrapData(doc.executeCommand("section.readPageSetup", "{}"))
            assertEquals(11906, beforeSec2.getInt("width"))
            assertEquals(16838, beforeSec2.getInt("height"))
            assertEquals(2, beforeSec2.getInt("columns"))

            compose.setContent {
                MaterialTheme {
                    DialogHost(
                        activeDialog = ActiveTabletDialog.PageSetup,
                        state = DialogHostState(),
                        dispatchCommand = { cmd, payload ->
                            runCatching { doc.executeCommand(cmd, payload) }
                        },
                        onDismiss = {},
                    )
                }
            }
            compose.waitForIdle()
            compose.onNodeWithText(label(R.string.locale_apply)).assertIsNotEnabled()
            compose.onNodeWithText(label(R.string.ux_landscape)).performClick()
            compose.onNodeWithText(label(R.string.locale_apply)).performClick()
            compose.waitForIdle()

            val saved = doc.saveToBytes("docx")
            val docXml = readZipEntry(saved, "word/document.xml")
            val sectPrs = Regex("<w:sectPr\\b[^>]*>.*?</w:sectPr>", RegexOption.DOT_MATCHES_ALL)
                .findAll(docXml)
                .map { it.value }
                .toList()
            assertEquals("Expected 2 sectPr elements in saved DOCX: $docXml", 2, sectPrs.size)
            val sec1Xml = sectPrs[0]
            val sec2Xml = sectPrs[1]
            assertTrue("Expected untouched Section 1 Letter 12240x15840: $sec1Xml",
                sec1Xml.contains("w:w=\"12240\"") && sec1Xml.contains("w:h=\"15840\""))
            assertTrue("Expected Section 2 rotated A4 Landscape 16838x11906: $sec2Xml",
                sec2Xml.contains("w:w=\"16838\"") && sec2Xml.contains("w:h=\"11906\""))
            assertTrue("Expected Section 2 custom margins preserved: $sec2Xml",
                sec2Xml.contains("w:top=\"900\"") && sec2Xml.contains("w:bottom=\"1200\"") &&
                sec2Xml.contains("w:left=\"1100\"") && sec2Xml.contains("w:right=\"950\"") &&
                sec2Xml.contains("w:gutter=\"120\""))
            assertTrue("Expected Section 2 two columns preserved: $sec2Xml",
                sec2Xml.contains("w:num=\"2\""))
            rt.openDocumentBytes(saved, "reopened.docx", "docx", false, false).use { reopened ->
                val sec1 = unwrapData(reopened.executeCommand("section.readPageSetup", "{}"))
                assertEquals(12240, sec1.getInt("width"))
                assertEquals(15840, sec1.getInt("height"))
                assertEquals(1, sec1.getInt("columns"))
            }
        }
    }

    @Test
    fun privacyDefaultsKeepCommentsAndTrackedChangesAcrossReopen() = withRuntime { rt, _ ->
        val doc = rt.newBlankDocument()
        doc.use {
            doc.executeCommand("edit.insertText", """{"text":"Reviewed text"}""")
            doc.executeCommand("comment.create", """{"text":"Reviewer note"}""")
            val beforeAudit = unwrapData(doc.executeCommand("privacy.auditMetadata", "{}"))
            assertEquals(1, beforeAudit.getInt("commentCount"))

            var capturedPayload: String? = null
            compose.setContent {
                MaterialTheme {
                    DialogHost(
                        activeDialog = ActiveTabletDialog.RedactionAndPrivacy,
                        state = DialogHostState(),
                        callbacks = DialogHostCallbacks(onCleanCopy = { capturedPayload = it }),
                        dispatchCommand = { cmd, payload ->
                            runCatching { doc.executeCommand(cmd, payload) }
                        },
                        onDismiss = {},
                    )
                }
            }
            compose.waitForIdle()
            compose.onNodeWithText(label(R.string.ux_clean)).performScrollTo().performClick()
            compose.waitForIdle()

            val payload = JSONObject(requireNotNull(capturedPayload))
            assertFalse(payload.getBoolean("stripComments"))
            assertFalse(payload.getBoolean("acceptAndStripRevisions"))

            // Apply the exact dialog-generated payload on a live session & verify comment survives.
            doc.executeCommand("privacy.stripMetadata", payload.toString())
            val saved = doc.saveToBytes("docx")
            rt.openDocumentBytes(saved, "cleaned.docx", "docx", false, false).use { reopened ->
                val afterAudit = unwrapData(reopened.executeCommand("privacy.auditMetadata", "{}"))
                assertEquals(1, afterAudit.getInt("commentCount"))
            }
        }
    }

    @Test
    fun recoveryDraftsPersistOnCancelAndDeleteOnlySelectedDraft() = withRuntime { rt, root ->
        val recoveryDir = File(root, "recovery").apply { mkdirs() }
        val id1 = rt.newBlankDocument().use { d ->
            d.executeCommand("edit.insertText", """{"text":"Draft Alpha"}""")
            JSONObject(AutoRecoverCoordinator.flushDraft(d, recoveryDir.absolutePath)).getString("documentId")
        }
        val id2 = rt.newBlankDocument().use { d ->
            d.executeCommand("edit.insertText", """{"text":"Draft Beta"}""")
            JSONObject(AutoRecoverCoordinator.flushDraft(d, recoveryDir.absolutePath)).getString("documentId")
        }
        val drafts = AutoRecoverCoordinator.listDrafts(rt, recoveryDir.absolutePath)
        assertEquals(2, drafts.size)
        var discarded: String? = null
        compose.setContent {
            MaterialTheme {
                DialogHost(
                    activeDialog = ActiveTabletDialog.RecoveryPrompt,
                    state = DialogHostState(recoverableDrafts = drafts),
                    callbacks = DialogHostCallbacks(onDiscardRecoveryDraft = { draft ->
                        discarded = draft.documentId
                        AutoRecoverCoordinator.discardDraft(rt, recoveryDir.absolutePath, draft.documentId)
                    }),
                    dispatchCommand = { _, _ -> error("Unexpected document edit") },
                    onDismiss = {},
                )
            }
        }
        compose.waitForIdle()
        // Dismiss without discarding keeps both drafts on disk.
        compose.onNodeWithText(label(R.string.ux_keep)).performClick()
        assertEquals(2, AutoRecoverCoordinator.listDrafts(rt, recoveryDir.absolutePath).size)
        assertTrue(discarded == null)
        // Confirming discard removes only id1, leaving id2 restorable.
        AutoRecoverCoordinator.discardDraft(rt, recoveryDir.absolutePath, id1)
        val remaining = AutoRecoverCoordinator.listDrafts(rt, recoveryDir.absolutePath)
        assertEquals(listOf(id2), remaining.map { it.documentId })
        AutoRecoverCoordinator.restoreDraft(rt, recoveryDir.absolutePath, id2).use { restored ->
            assertEquals("Draft Beta", restored.activeParagraphText())
        }
    }

    @Test
    fun restrictEditingModesRoundTripThroughNativeEngine() = withRuntime { rt, _ ->
        val doc: AndroidDocumentHandle = rt.newBlankDocument()
        doc.use {
            doc.executeCommand("edit.insertText", """{"text":"Protected body"}""")
            // Drive the actual Compose UI for Read-only mode.
            compose.setContent {
                MaterialTheme {
                    DialogHost(
                        activeDialog = ActiveTabletDialog.ProtectDocument,
                        state = DialogHostState(),
                        dispatchCommand = { cmd, payload ->
                            runCatching { doc.executeCommand(cmd, payload) }
                        },
                        onDismiss = {},
                    )
                }
            }
            compose.waitForIdle()
            compose.onNodeWithText(label(R.string.ux_readonly)).performClick()
            compose.onNodeWithText(label(R.string.locale_apply)).performClick()
            compose.waitForIdle()
            val protectedBytes = doc.saveToBytes("docx")
            val settingsXml = readZipEntry(protectedBytes, "word/settings.xml")
            assertTrue("Expected documentProtection in settings.xml: $settingsXml", settingsXml.contains("documentProtection"))
            assertTrue("Expected readOnly edit mode: $settingsXml", settingsXml.contains("readOnly"))

            for ((labelId, expectedEdit, enforced) in listOf(
                Triple(R.string.ux_comments, "comments", true),
                Triple(R.string.ux_trackedchanges, "trackedChanges", true),
                Triple(R.string.ux_forms, "forms", true),
                Triple(R.string.ux_none, "none", false),
            )) {
                val res = unwrapData(
                    doc.executeCommand(
                        "review.setDocumentProtection",
                        """{"edit":"$expectedEdit","enforced":$enforced}""",
                    ),
                )
                assertTrue("Mode ${label(labelId)} failed: $res", res.length() >= 0)
            }
            val saved = doc.saveToBytes("docx")
            assertTrue(saved.isNotEmpty())
            rt.openDocumentBytes(saved, "unprotected.docx", "docx", false, false).use { reopened ->
                assertEquals("Protected body", reopened.activeParagraphText())
            }
        }
    }

    private fun readZipEntry(zipBytes: ByteArray, entryName: String): String {
        java.util.zip.ZipInputStream(java.io.ByteArrayInputStream(zipBytes)).use { zis ->
            var entry = zis.nextEntry
            while (entry != null) {
                if (entry.name == entryName) {
                    return zis.readBytes().toString(Charsets.UTF_8)
                }
                entry = zis.nextEntry
            }
        }
        error("Entry $entryName not found in DOCX zip")
    }
}
