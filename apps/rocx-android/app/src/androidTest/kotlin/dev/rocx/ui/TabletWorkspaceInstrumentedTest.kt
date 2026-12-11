package dev.rocx.ui

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.rocx.BuildConfig
import dev.rocx.MainActivity
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class TabletWorkspaceInstrumentedTest {

    @get:Rule
    val composeRule = createAndroidComposeRule<MainActivity>()

    @Test
    fun startScreenOpensBlankDocumentSwitchesChromeAndTogglesPaneAndCanvas() {
        val smallestWidthDp = composeRule.activity.resources.configuration.smallestScreenWidthDp
        assertTrue(
            "Expected tablet smallestScreenWidthDp >= 600, got $smallestWidthDp",
            smallestWidthDp >= 600,
        )

        composeRule.onNodeWithText("Blank Document").assertIsDisplayed()
        composeRule.onNodeWithText("Open Document").assertIsDisplayed()

        // Verify About dialog opens and reports the compiled edition.
        composeRule.onNodeWithContentDescription("About").performClick()
        val expectedTitle = if (BuildConfig.IS_PRO) "About Rocx Pro" else "About Rocx"
        composeRule.onNodeWithText(expectedTitle).assertIsDisplayed()
        composeRule.onNodeWithText("Close").performClick()

        // Create a live blank document via librocx_android.so.
        composeRule.onNodeWithText("Blank Document").performClick()
        composeRule.waitUntil(timeoutMillis = 15_000L) {
            composeRule.onAllNodesWithText("Page 1 of 1").fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithText("Page 1 of 1").assertIsDisplayed()
        composeRule.onNodeWithText("Ribbon Mode").assertIsDisplayed()

        // Switch live between Ribbon and Classic UI chrome.
        composeRule.onNodeWithText("Ribbon Mode").performClick()
        composeRule.onNodeWithText("Classic Mode").assertIsDisplayed()
        composeRule.onNodeWithText("Classic Mode").performClick()
        composeRule.onNodeWithText("Ribbon Mode").assertIsDisplayed()

        // Open Navigation side pane and toggle Dark Canvas.
        composeRule.onNodeWithContentDescription("Navigation").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithText("Headings: 0").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("Headings: 0").assertIsDisplayed()

        composeRule.onNodeWithContentDescription("Dark Canvas").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodes(
                androidx.compose.ui.test.hasContentDescription("Light Canvas")
            ).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithContentDescription("Light Canvas").assertIsDisplayed()

        composeRule.onNodeWithContentDescription("Light Canvas").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodes(
                androidx.compose.ui.test.hasContentDescription("Dark Canvas")
            ).fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithContentDescription("Dark Canvas").assertIsDisplayed()
    }
}
