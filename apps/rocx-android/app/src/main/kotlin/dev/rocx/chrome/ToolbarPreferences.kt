package dev.rocx.chrome

import android.content.SharedPreferences

/**
 * Persisted Android tablet chrome and toolbar customization preferences.
 */
data class ToolbarPreferencesSnapshot(
    val chromeMode: ChromeMode = ChromeMode.RIBBON,
    val customQatSlotIds: List<String> = QatSlotRegistry.DEFAULT_QAT_SLOTS,
    val ribbonCollapsed: Boolean = false,
    val hiddenClassicToolbarIds: Set<String> = emptySet(),
)

/**
 * Minimal key-value abstraction over [SharedPreferences] so encoding and persistence logic can
 * be unit-tested on the JVM without Android framework mocks.
 */
interface ToolbarPrefsBackend {
    fun getString(key: String, defValue: String?): String?
    fun putString(key: String, value: String)
    fun getBoolean(key: String, defValue: Boolean): Boolean
    fun putBoolean(key: String, value: Boolean)
}

/**
 * [ToolbarPrefsBackend] backed by Android [SharedPreferences] using asynchronous `apply()`.
 */
class SharedPreferencesToolbarBackend(
    private val prefs: SharedPreferences,
) : ToolbarPrefsBackend {
    override fun getString(key: String, defValue: String?): String? =
        prefs.getString(key, defValue)

    override fun putString(key: String, value: String) {
        prefs.edit().putString(key, value).apply()
    }

    override fun getBoolean(key: String, defValue: Boolean): Boolean =
        prefs.getBoolean(key, defValue)

    override fun putBoolean(key: String, value: Boolean) {
        prefs.edit().putBoolean(key, value).apply()
    }
}

/**
 * Pure Kotlin serialization, sanitization, and toggling helpers for toolbar preferences.
 */
object ToolbarPreferencesCodec {
    const val KEY_CHROME_MODE: String = "toolbar_chrome_mode"
    const val KEY_QAT_SLOTS: String = "toolbar_qat_slots"
    const val KEY_RIBBON_COLLAPSED: String = "toolbar_ribbon_collapsed"
    const val KEY_HIDDEN_CLASSIC_TOOLBARS: String = "toolbar_hidden_classic_ids"

    const val MAX_HIDDEN_TOOLBAR_IDS: Int = 16
    const val MAX_TOOLBAR_ID_LEN: Int = 64

    fun encodeQatSlots(slotIds: List<String>): String =
        QatSlotRegistry.sanitize(slotIds).joinToString(",")

    fun decodeQatSlots(raw: String?): List<String> {
        if (raw.isNullOrBlank()) return QatSlotRegistry.DEFAULT_QAT_SLOTS
        return QatSlotRegistry.sanitize(raw.split(','))
    }

    fun sanitizeHiddenToolbarIds(ids: Collection<String>): Set<String> {
        val clean = sortedSetOf<String>()
        for (raw in ids) {
            val trimmed = raw.trim()
            if (trimmed.isEmpty() || trimmed.length > MAX_TOOLBAR_ID_LEN) continue
            if (trimmed.any { it.isISOControl() || it == ',' }) continue
            clean.add(trimmed)
            if (clean.size >= MAX_HIDDEN_TOOLBAR_IDS) break
        }
        return clean
    }

    fun encodeHiddenToolbarIds(ids: Collection<String>): String =
        sanitizeHiddenToolbarIds(ids).joinToString(",")

    fun decodeHiddenToolbarIds(raw: String?): Set<String> {
        if (raw.isNullOrBlank()) return emptySet()
        return sanitizeHiddenToolbarIds(raw.split(','))
    }

    fun toggleHiddenToolbar(current: Set<String>, toolbarId: String): Set<String> {
        val normalized = sanitizeHiddenToolbarIds(current)
        val candidate = sanitizeHiddenToolbarIds(listOf(toolbarId)).firstOrNull() ?: return normalized
        val next = LinkedHashSet(normalized)
        if (!next.add(candidate)) {
            next.remove(candidate)
        }
        return sanitizeHiddenToolbarIds(next)
    }
}

/**
 * Loads and persists [ToolbarPreferencesSnapshot] fields via [ToolbarPrefsBackend].
 */
class ToolbarPreferencesStore(
    private val backend: ToolbarPrefsBackend,
) {
    fun load(): ToolbarPreferencesSnapshot {
        val chromeMode = ChromeMode.fromId(
            backend.getString(ToolbarPreferencesCodec.KEY_CHROME_MODE, ChromeMode.RIBBON.id)
                ?: ChromeMode.RIBBON.id,
        )
        val customQatSlotIds = ToolbarPreferencesCodec.decodeQatSlots(
            backend.getString(ToolbarPreferencesCodec.KEY_QAT_SLOTS, null),
        )
        val ribbonCollapsed = backend.getBoolean(
            ToolbarPreferencesCodec.KEY_RIBBON_COLLAPSED,
            false,
        )
        val hiddenClassicToolbarIds = ToolbarPreferencesCodec.decodeHiddenToolbarIds(
            backend.getString(ToolbarPreferencesCodec.KEY_HIDDEN_CLASSIC_TOOLBARS, null),
        )
        return ToolbarPreferencesSnapshot(
            chromeMode = chromeMode,
            customQatSlotIds = customQatSlotIds,
            ribbonCollapsed = ribbonCollapsed,
            hiddenClassicToolbarIds = hiddenClassicToolbarIds,
        )
    }

    fun save(snapshot: ToolbarPreferencesSnapshot) {
        saveChromeMode(snapshot.chromeMode)
        saveCustomQatSlotIds(snapshot.customQatSlotIds)
        saveRibbonCollapsed(snapshot.ribbonCollapsed)
        saveHiddenClassicToolbarIds(snapshot.hiddenClassicToolbarIds)
    }

    fun saveChromeMode(mode: ChromeMode) {
        backend.putString(ToolbarPreferencesCodec.KEY_CHROME_MODE, mode.id)
    }

    fun saveCustomQatSlotIds(slotIds: List<String>): List<String> {
        val sanitized = QatSlotRegistry.sanitize(slotIds)
        backend.putString(
            ToolbarPreferencesCodec.KEY_QAT_SLOTS,
            ToolbarPreferencesCodec.encodeQatSlots(sanitized),
        )
        return sanitized
    }

    fun saveRibbonCollapsed(collapsed: Boolean) {
        backend.putBoolean(ToolbarPreferencesCodec.KEY_RIBBON_COLLAPSED, collapsed)
    }

    fun saveHiddenClassicToolbarIds(hiddenIds: Collection<String>): Set<String> {
        val sanitized = ToolbarPreferencesCodec.sanitizeHiddenToolbarIds(hiddenIds)
        backend.putString(
            ToolbarPreferencesCodec.KEY_HIDDEN_CLASSIC_TOOLBARS,
            ToolbarPreferencesCodec.encodeHiddenToolbarIds(sanitized),
        )
        return sanitized
    }

    fun toggleHiddenClassicToolbar(current: Set<String>, toolbarId: String): Set<String> {
        val next = ToolbarPreferencesCodec.toggleHiddenToolbar(current, toolbarId)
        return saveHiddenClassicToolbarIds(next)
    }
}
