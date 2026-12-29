package dev.rocx.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsNotEnabled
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
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.rocx_android.AndroidRecoverableDraft

@RunWith(AndroidJUnit4::class)
class DialogSafetyInstrumentedTest {
    @get:Rule
    val compose = createComposeRule()

    private fun label(id: Int) = InstrumentationRegistry.getInstrumentation().targetContext.getString(id)

    @Test
    fun orientationOnlySendsOneGuardedEdit() {
        val edits = mutableListOf<Pair<String, String>>()
        val snapshot = """{"data":{"anchor":"23","revision":"41","width":11906,"height":16838,
            "top":720,"bottom":1440,"left":1240,"right":880,"gutter":100,"columns":2,
            "space":240,"separator":true,"presets":{"a4":[11906,16838]}}}"""
        compose.setContent {
            MaterialTheme {
                DialogHost(
                    activeDialog = ActiveTabletDialog.PageSetup,
                    state = DialogHostState(),
                    dispatchCommand = { command, payload ->
                        if (command == "section.readPageSetup") Result.success(snapshot)
                        else {
                            edits.add(command to payload)
                            Result.success("{}")
                        }
                    },
                    onDismiss = {},
                )
            }
        }
        compose.onNodeWithText(label(R.string.locale_apply)).assertIsNotEnabled()
        compose.onNodeWithText(label(R.string.ux_landscape)).performClick()
        compose.onNodeWithText(label(R.string.locale_apply)).performClick()
        compose.runOnIdle {
            assertEquals("section.pageSetupExtended", edits.single().first)
            val payload = JSONObject(edits.single().second)
            assertEquals(3, payload.length())
            assertEquals("landscape", payload.getString("orientation"))
            assertEquals("23", payload.getString("expectedAnchor"))
            assertEquals("41", payload.getString("expectedRevision"))
        }
    }

    @Test
    fun cleanCopyLeavesBothReviewActionsOffAndNeverMutatesTheOriginal() {
        val calls = mutableListOf<String>()
        var payload: String? = null
        compose.setContent {
            MaterialTheme {
                DialogHost(
                    activeDialog = ActiveTabletDialog.RedactionAndPrivacy,
                    state = DialogHostState(),
                    callbacks = DialogHostCallbacks(onCleanCopy = { payload = it }),
                    dispatchCommand = { command, _ ->
                        calls.add(command)
                        Result.success("""{"data":{"count":0}}""")
                    },
                    onDismiss = {},
                )
            }
        }
        compose.onNodeWithText(label(R.string.ux_clean)).performScrollTo().performClick()
        compose.runOnIdle {
            val options = JSONObject(requireNotNull(payload))
            assertFalse(options.getBoolean("stripComments"))
            assertFalse(options.getBoolean("acceptAndStripRevisions"))
            assertFalse(calls.contains("privacy.stripMetadata"))
        }
    }

    @Test
    fun cancelDiscardDoesNotDeleteTheDraft() {
        val draft = AndroidRecoverableDraft("draft1", "Letter", 3uL, 4uL, 100uL)
        var discarded: AndroidRecoverableDraft? = null
        compose.setContent {
            MaterialTheme {
                DialogHost(
                    activeDialog = ActiveTabletDialog.RecoveryPrompt,
                    state = DialogHostState(recoverableDrafts = listOf(draft)),
                    callbacks = DialogHostCallbacks(onDiscardRecoveryDraft = { discarded = it }),
                    dispatchCommand = { _, _ -> error("Unexpected document edit") },
                    onDismiss = {},
                )
            }
        }
        compose.onNodeWithText(label(R.string.ux_discard)).performClick()
        compose.onNodeWithText(label(R.string.locale_cancel)).performClick()
        compose.runOnIdle { assertNull(discarded) }
    }
}
