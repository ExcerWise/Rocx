package dev.rocx.dialogs

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ZoteroPolicyTest {
    @Test
    fun networkPolicyBlocksAirgappedAndMdmEnvironments() {
        assertTrue(ZoteroNetworkPolicy.isWebApiAllowed(isAirgappedBuild = false, policyBlockExternalNetwork = false))
        assertNull(ZoteroNetworkPolicy.webApiBlockReason(isAirgappedBuild = false, policyBlockExternalNetwork = false))

        assertFalse(ZoteroNetworkPolicy.isWebApiAllowed(isAirgappedBuild = true, policyBlockExternalNetwork = false))
        assertNotNull(ZoteroNetworkPolicy.webApiBlockReason(isAirgappedBuild = true, policyBlockExternalNetwork = false))

        assertFalse(ZoteroNetworkPolicy.isWebApiAllowed(isAirgappedBuild = false, policyBlockExternalNetwork = true))
        assertNotNull(ZoteroNetworkPolicy.webApiBlockReason(isAirgappedBuild = false, policyBlockExternalNetwork = true))
    }

    @Test
    fun payloadBuildersProduceValidSchemaAndRouteSlots() {
        val cfg = ZoteroCommandPayloads.configureWebApi(
            enabled = true,
            webUserId = " 12345 ",
            apiKey = "secret-token",
        )
        assertTrue(cfg.contains("\"webUserId\":\"12345\""))
        assertTrue(cfg.contains("\"mode\":\"webApi\""))

        val cleared = ZoteroCommandPayloads.configureWebApi(
            enabled = false,
            webUserId = "",
            clearApiKey = true,
        )
        assertTrue(cleared.contains("\"clearApiKey\":true"))

        assertEquals(ActiveTabletDialog.ZoteroCitation, DialogSlotRouter.dialogForSlotId("zotero.addEditCitation"))
        assertEquals(ActiveTabletDialog.ZoteroPrefs, DialogSlotRouter.dialogForSlotId("zotero.documentPrefs"))
        assertEquals(ActiveTabletDialog.ZoteroUnlinkConfirm, DialogSlotRouter.dialogForSlotId("zotero.unlinkCitations"))
    }
}
