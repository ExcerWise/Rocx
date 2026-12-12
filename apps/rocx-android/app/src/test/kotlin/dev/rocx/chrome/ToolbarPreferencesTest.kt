package dev.rocx.chrome

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private class FakeToolbarPrefsBackend : ToolbarPrefsBackend {
    private val strings = HashMap<String, String>()
    private val booleans = HashMap<String, Boolean>()

    override fun getString(key: String, defValue: String?): String? =
        strings[key] ?: defValue

    override fun putString(key: String, value: String) {
        strings[key] = value
    }

    override fun getBoolean(key: String, defValue: Boolean): Boolean =
        booleans[key] ?: defValue

    override fun putBoolean(key: String, value: Boolean) {
        booleans[key] = value
    }

    fun putRawString(key: String, value: String) {
        strings[key] = value
    }
}

class ToolbarPreferencesTest {
    @Test
    fun emptyBackendLoadsExpectedDefaults() {
        val store = ToolbarPreferencesStore(FakeToolbarPrefsBackend())
        val loaded = store.load()

        assertEquals(ChromeMode.RIBBON, loaded.chromeMode)
        assertEquals(QatSlotRegistry.DEFAULT_QAT_SLOTS, loaded.customQatSlotIds)
        assertFalse(loaded.ribbonCollapsed)
        assertTrue(loaded.hiddenClassicToolbarIds.isEmpty())
    }

    @Test
    fun qatCustomizationPersistsOrderDeduplicationAndHandlesCorruptInputs() {
        val backend = FakeToolbarPrefsBackend()
        val store = ToolbarPreferencesStore(backend)

        val saved = store.saveCustomQatSlotIds(
            listOf("text.bold", "unknown.slot", "file.save", "text.bold", " edit.undo "),
        )
        assertEquals(listOf("text.bold", "file.save", "edit.undo"), saved)

        // Fresh store over same backend simulates app restart / new document load.
        val reloaded = ToolbarPreferencesStore(backend).load()
        assertEquals(listOf("text.bold", "file.save", "edit.undo"), reloaded.customQatSlotIds)

        // Blank or entirely invalid raw string falls back safely to defaults.
        backend.putRawString(ToolbarPreferencesCodec.KEY_QAT_SLOTS, " ,bogus.slot, ")
        assertEquals(
            QatSlotRegistry.DEFAULT_QAT_SLOTS,
            ToolbarPreferencesStore(backend).load().customQatSlotIds,
        )
    }

    @Test
    fun classicToolbarVisibilityTogglesSanitizesAndPersists() {
        val backend = FakeToolbarPrefsBackend()
        val store = ToolbarPreferencesStore(backend)

        val afterHideFmt = store.toggleHiddenClassicToolbar(emptySet(), "formatting")
        assertEquals(setOf("formatting"), afterHideFmt)

        val afterHideRev = store.toggleHiddenClassicToolbar(afterHideFmt, "reviewing")
        assertEquals(setOf("formatting", "reviewing"), afterHideRev)
        assertEquals(setOf("formatting", "reviewing"), ToolbarPreferencesStore(backend).load().hiddenClassicToolbarIds)

        // Toggling formatting again makes it visible (removes from hidden set).
        val afterShowFmt = store.toggleHiddenClassicToolbar(afterHideRev, "formatting")
        assertEquals(setOf("reviewing"), afterShowFmt)
        assertEquals(setOf("reviewing"), ToolbarPreferencesStore(backend).load().hiddenClassicToolbarIds)

        // Sanitization drops blank, control characters, commas, oversized IDs, and caps count.
        val rawCandidates = mutableListOf(
            " ",
            "bad,id",
            "ctrl\nid",
            "x".repeat(ToolbarPreferencesCodec.MAX_TOOLBAR_ID_LEN + 1),
        )
        for (i in 0 until (ToolbarPreferencesCodec.MAX_HIDDEN_TOOLBAR_IDS + 5)) {
            rawCandidates.add("tb_${i.toString().padStart(2, '0')}")
        }
        val sanitized = ToolbarPreferencesCodec.sanitizeHiddenToolbarIds(rawCandidates)
        assertEquals(ToolbarPreferencesCodec.MAX_HIDDEN_TOOLBAR_IDS, sanitized.size)
        assertFalse(sanitized.any { it.contains(',') || it.isBlank() })
        assertEquals(
            sanitized,
            ToolbarPreferencesCodec.decodeHiddenToolbarIds(
                ToolbarPreferencesCodec.encodeHiddenToolbarIds(sanitized),
            ),
        )
    }

    @Test
    fun chromeModeAndRibbonCollapsedPersistAcrossReload() {
        val backend = FakeToolbarPrefsBackend()
        val store = ToolbarPreferencesStore(backend)

        store.saveChromeMode(ChromeMode.CLASSIC)
        store.saveRibbonCollapsed(true)
        val reloaded = ToolbarPreferencesStore(backend).load()
        assertEquals(ChromeMode.CLASSIC, reloaded.chromeMode)
        assertTrue(reloaded.ribbonCollapsed)

        // Case-insensitive and invalid ChromeMode fallback.
        backend.putRawString(ToolbarPreferencesCodec.KEY_CHROME_MODE, " CLASSIC ")
        assertEquals(ChromeMode.CLASSIC, ToolbarPreferencesStore(backend).load().chromeMode)
        backend.putRawString(ToolbarPreferencesCodec.KEY_CHROME_MODE, "unknown_mode")
        assertEquals(ChromeMode.RIBBON, ToolbarPreferencesStore(backend).load().chromeMode)
    }

    @Test
    fun fullSnapshotRoundTripPreservesAllToolbarCustomizations() {
        val backend = FakeToolbarPrefsBackend()
        val store = ToolbarPreferencesStore(backend)

        val snapshot = ToolbarPreferencesSnapshot(
            chromeMode = ChromeMode.CLASSIC,
            customQatSlotIds = listOf("edit.undo", "text.italic", "file.exportPdf"),
            ribbonCollapsed = true,
            hiddenClassicToolbarIds = setOf("formatting", "reviewing"),
        )
        store.save(snapshot)

        val reloaded = ToolbarPreferencesStore(backend).load()
        assertEquals(snapshot, reloaded)
    }
}
