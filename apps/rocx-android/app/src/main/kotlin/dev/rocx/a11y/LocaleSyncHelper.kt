package dev.rocx.a11y

import android.app.LocaleManager
import android.content.Context
import android.os.LocaleList
import androidx.compose.ui.unit.LayoutDirection
import uniffi.rocx_android.AndroidDocumentHandle

/**
 * Synchronizes Android 13+ per-app locales via [LocaleManager] with `AndroidDocumentHandle.setLocale`
 * and maps RTL/LTR directionality to Compose [LayoutDirection].
 */
object LocaleSyncHelper {
    private val RTL_PRIMARY_SUBTAGS = setOf(
        "ar",
        "fa",
        "he",
        "iw",
        "ps",
        "sd",
        "ug",
        "ur",
        "yi",
    )

    /**
     * Maps the boolean returned by `AndroidDocumentHandle.setLocale` into Compose [LayoutDirection].
     */
    fun layoutDirectionForRtl(isRtl: Boolean): LayoutDirection =
        if (isRtl) LayoutDirection.Rtl else LayoutDirection.Ltr

    /**
     * Pure Kotlin heuristic checking whether a BCP-47 tag's primary language subtag is RTL.
     */
    fun isRtlLanguageTag(bcp47Tag: String): Boolean {
        val primary = bcp47Tag.trim()
            .substringBefore('-')
            .substringBefore('_')
            .lowercase()
        return primary in RTL_PRIMARY_SUBTAGS
    }

    /**
     * Normalizes a BCP-47 tag before applying it to [LocaleManager] or `doc.setLocale`.
     */
    fun normalizeLanguageTag(bcp47Tag: String): String {
        val trimmed = bcp47Tag.trim().replace('_', '-')
        require(trimmed.isNotEmpty()) { "BCP-47 language tag must not be blank" }
        return trimmed
    }

    /**
     * Updates Android 13+ per-app locales via [LocaleManager.setApplicationLocales].
     */
    fun applyApplicationLocale(context: Context, bcp47Tag: String) {
        val normalized = normalizeLanguageTag(bcp47Tag)
        val localeManager = context.getSystemService(LocaleManager::class.java) ?: return
        localeManager.applicationLocales = LocaleList.forLanguageTags(normalized)
    }

    /**
     * Updates both [doc] localization and the Android 13+ per-app [LocaleManager], returning the
     * resulting Compose [LayoutDirection].
     */
    fun syncDocumentAndAppLocale(
        context: Context,
        doc: AndroidDocumentHandle,
        bcp47Tag: String,
    ): LayoutDirection {
        val normalized = normalizeLanguageTag(bcp47Tag)
        val isRtl = doc.setLocale(normalized)
        applyApplicationLocale(context, normalized)
        return layoutDirectionForRtl(isRtl)
    }

    /**
     * Returns the current per-app locale BCP-47 tag from [LocaleManager], or `null` if unset.
     */
    fun currentApplicationLocaleTag(context: Context): String? {
        val locales = context.getSystemService(LocaleManager::class.java)?.applicationLocales
            ?: return null
        if (locales.isEmpty) return null
        return locales[0]?.toLanguageTag()?.takeIf { it.isNotBlank() }
    }
}
