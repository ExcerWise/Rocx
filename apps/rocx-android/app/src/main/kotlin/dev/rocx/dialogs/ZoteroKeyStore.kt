package dev.rocx.dialogs

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Pure JVM policy helper enforcing air-gapped builds and enterprise MDM `block_external_network`
 * for Zotero Web API v3 connections.
 */
object ZoteroNetworkPolicy {
    fun isWebApiAllowed(
        isAirgappedBuild: Boolean,
        policyBlockExternalNetwork: Boolean,
    ): Boolean = !isAirgappedBuild && !policyBlockExternalNetwork

    fun webApiBlockReason(
        isAirgappedBuild: Boolean,
        policyBlockExternalNetwork: Boolean,
    ): String? = when {
        isAirgappedBuild ->
            "Zotero Web API is disabled in this air-gapped edition. Offline document-cache editing remains available."
        policyBlockExternalNetwork ->
            "Zotero Web API is blocked by enterprise MDM policy (block_external_network). Offline document-cache editing remains available."
        else -> null
    }
}

/**
 * Non-secret Zotero preferences stored in app-private `SharedPreferences`.
 */
data class ZoteroStoredSettings(
    val enabled: Boolean = false,
    val webUserId: String = "",
    val defaultStyleId: String = "http://www.zotero.org/styles/apa",
    val defaultLocale: String = "en-US",
    val hasApiKey: Boolean = false,
)

/**
 * Android Keystore AES-256-GCM storage for the optional Zotero Web API v3 key.
 *
 * Never stores plaintext API keys in `SharedPreferences`, `.docx` files, or logs.
 */
object ZoteroKeyStore {
    private const val PREFS_NAME = "rocx_zotero_prefs"
    private const val KEY_ALIAS = "rocx_zotero_web_api_key_v1"
    private const val KEY_CIPHERTEXT = "web_api_key_enc"
    private const val KEY_ENABLED = "enabled"
    private const val KEY_WEB_USER_ID = "web_user_id"
    private const val KEY_DEFAULT_STYLE = "default_style_id"
    private const val KEY_DEFAULT_LOCALE = "default_locale"
    private const val GCM_TAG_BITS = 128

    fun loadSettings(context: Context): ZoteroStoredSettings {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return ZoteroStoredSettings(
            enabled = prefs.getBoolean(KEY_ENABLED, false),
            webUserId = prefs.getString(KEY_WEB_USER_ID, "") ?: "",
            defaultStyleId = prefs.getString(
                KEY_DEFAULT_STYLE,
                "http://www.zotero.org/styles/apa",
            ) ?: "http://www.zotero.org/styles/apa",
            defaultLocale = prefs.getString(KEY_DEFAULT_LOCALE, "en-US") ?: "en-US",
            hasApiKey = !prefs.getString(KEY_CIPHERTEXT, null).isNullOrBlank(),
        )
    }

    fun saveSettings(context: Context, settings: ZoteroStoredSettings) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit()
            .putBoolean(KEY_ENABLED, settings.enabled)
            .putString(KEY_WEB_USER_ID, settings.webUserId.trim())
            .putString(KEY_DEFAULT_STYLE, settings.defaultStyleId.trim())
            .putString(KEY_DEFAULT_LOCALE, settings.defaultLocale.trim())
            .apply()
    }

    fun saveApiKey(context: Context, rawKey: String) {
        val trimmed = rawKey.trim()
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (trimmed.isEmpty()) {
            prefs.edit().remove(KEY_CIPHERTEXT).apply()
            return
        }
        val secretKey = getOrCreateSecretKey()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, secretKey)
        val ivB64 = Base64.encodeToString(cipher.iv, Base64.NO_WRAP)
        val ctB64 = Base64.encodeToString(
            cipher.doFinal(trimmed.toByteArray(Charsets.UTF_8)),
            Base64.NO_WRAP,
        )
        prefs.edit().putString(KEY_CIPHERTEXT, "$ivB64:$ctB64").apply()
    }

    fun loadApiKey(context: Context): String? {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val packed = prefs.getString(KEY_CIPHERTEXT, null) ?: return null
        val parts = packed.split(':', limit = 2)
        if (parts.size != 2) return null
        return runCatching {
            val iv = Base64.decode(parts[0], Base64.NO_WRAP)
            val ct = Base64.decode(parts[1], Base64.NO_WRAP)
            val secretKey = getOrCreateSecretKey()
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(GCM_TAG_BITS, iv))
            String(cipher.doFinal(ct), Charsets.UTF_8).trim().takeIf { it.isNotEmpty() }
        }.getOrNull()
    }

    fun clearApiKey(context: Context) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().remove(KEY_CIPHERTEXT).apply()
    }

    private fun getOrCreateSecretKey(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val existing = ks.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) return existing
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        gen.init(spec)
        return gen.generateKey()
    }
}
