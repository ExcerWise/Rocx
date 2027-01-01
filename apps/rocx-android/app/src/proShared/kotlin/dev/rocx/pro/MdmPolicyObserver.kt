package dev.rocx.pro

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.RestrictionsManager
import android.net.Uri
import dev.rocx.BuildConfig
import uniffi.rocx_android.AndroidPolicyConfig
import java.io.File
import java.io.FileOutputStream

/**
 * Observes Android Enterprise Managed Configurations via [RestrictionsManager] and
 * [Intent.ACTION_APPLICATION_RESTRICTIONS_CHANGED], translating them into [AndroidPolicyConfig]
 * and enforcing `blockExternalNetwork = true` on air-gapped builds.
 */
class MdmPolicyObserver internal constructor(
    private val appContext: Context?,
    private val forceAirgapped: Boolean,
    private val customPolicyReader: (() -> AndroidPolicyConfig)?,
    private val customRegisterReceiver: ((BroadcastReceiver) -> Unit)?,
    private val customUnregisterReceiver: ((BroadcastReceiver) -> Unit)?,
) {
    constructor(
        context: Context,
        forceAirgapped: Boolean = BuildConfig.IS_AIRGAPPED,
    ) : this(
        appContext = context.applicationContext ?: context,
        forceAirgapped = forceAirgapped,
        customPolicyReader = null,
        customRegisterReceiver = null,
        customUnregisterReceiver = null,
    )

    private val lock = Any()

    @Volatile
    private var receiverRegistered = false

    @Volatile
    private var latestPolicy: AndroidPolicyConfig? = null

    @Volatile
    private var policyListener: ((AndroidPolicyConfig) -> Unit)? = null

    private val restrictionsReceiver = object : BroadcastReceiver() {
        override fun onReceive(ctx: Context?, intent: Intent?) {
            if (intent?.action != Intent.ACTION_APPLICATION_RESTRICTIONS_CHANGED) return
            val updated = readCurrentPolicy()
            policyListener?.invoke(updated)
        }
    }

    /**
     * Reads current managed configuration restrictions from [RestrictionsManager].
     */
    fun readCurrentPolicy(): AndroidPolicyConfig {
        val custom = customPolicyReader
        if (custom != null) {
            val base = custom()
            val enforced = if (forceAirgapped) base.copy(blockExternalNetwork = true) else base
            latestPolicy = enforced
            return enforced
        }
        val ctx = appContext ?: return MdmRestrictionsParser.defaultPolicy(forceAirgapped = forceAirgapped)
        val manager = runCatching {
            ctx.getSystemService(RestrictionsManager::class.java)
        }.getOrNull()
        val bundle = runCatching { manager?.applicationRestrictions }.getOrNull()
        val parsed = MdmRestrictionsParser.parseFromBundle(
            bundle = bundle,
            forceAirgapped = forceAirgapped,
            resolveTemplateUri = { rawUri -> stageTemplateIfContentUri(ctx, rawUri) },
            resolveCompliancePackUri = { rawUri -> stageCompliancePackIfContentUri(ctx, rawUri) },
        )
        latestPolicy = parsed
        return parsed
    }

    /**
     * Returns the most recently observed policy, or reads it on demand if not yet initialized.
     */
    fun currentPolicy(): AndroidPolicyConfig = latestPolicy ?: readCurrentPolicy()

    /**
     * Registers the restrictions-changed receiver (not exported) and immediately emits the
     * current policy snapshot to [onPolicyChanged].
     */
    fun start(onPolicyChanged: (AndroidPolicyConfig) -> Unit) {
        synchronized(lock) {
            policyListener = onPolicyChanged
            if (!receiverRegistered) {
                val registerCustom = customRegisterReceiver
                val ctx = appContext
                if (registerCustom != null) {
                    registerCustom(restrictionsReceiver)
                    receiverRegistered = true
                } else if (ctx != null) {
                    val filter = IntentFilter(Intent.ACTION_APPLICATION_RESTRICTIONS_CHANGED)
                    ctx.registerReceiver(
                        restrictionsReceiver,
                        filter,
                        Context.RECEIVER_NOT_EXPORTED,
                    )
                    receiverRegistered = true
                }
            }
        }
        onPolicyChanged(readCurrentPolicy())
    }

    /**
     * Unregisters the restrictions-changed receiver cleanly.
     */
    fun stop() {
        synchronized(lock) {
            policyListener = null
            if (receiverRegistered) {
                val unregisterCustom = customUnregisterReceiver
                val ctx = appContext
                if (unregisterCustom != null) {
                    runCatching { unregisterCustom(restrictionsReceiver) }
                } else if (ctx != null) {
                    runCatching { ctx.unregisterReceiver(restrictionsReceiver) }
                }
                receiverRegistered = false
            }
        }
    }

    private fun stageTemplateIfContentUri(ctx: Context, rawUri: String): String? {
        if (!rawUri.startsWith("content://", ignoreCase = true)) {
            return rawUri
        }
        return runCatching {
            val uri = Uri.parse(rawUri)
            val mdmDir = File(ctx.filesDir, "mdm").apply { mkdirs() }
            val tempFile = File(mdmDir, "mandatory_template.dotx.tmp")
            val destFile = File(mdmDir, "mandatory_template.dotx")
            ctx.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(tempFile).use { output ->
                    val buffer = ByteArray(8192)
                    var total = 0L
                    while (true) {
                        val read = input.read(buffer)
                        if (read <= 0) break
                        total += read
                        require(total <= MAX_TEMPLATE_BYTES) {
                            "Mandatory template exceeds $MAX_TEMPLATE_BYTES bytes"
                        }
                        output.write(buffer, 0, read)
                    }
                }
            } ?: return@runCatching null

            if (destFile.exists()) {
                destFile.delete()
            }
            if (!tempFile.renameTo(destFile)) {
                tempFile.copyTo(destFile, overwrite = true)
                tempFile.delete()
            }
            destFile.absolutePath
        }.getOrNull()
    }

    private fun stageCompliancePackIfContentUri(ctx: Context, rawUri: String): String? {
        if (!rawUri.startsWith("content://", ignoreCase = true)) {
            return rawUri
        }
        return runCatching {
            val uri = Uri.parse(rawUri)
            val digest = java.security.MessageDigest.getInstance("SHA-256")
                .digest(rawUri.toByteArray(Charsets.UTF_8))
            val prefix = digest.take(8).joinToString("") { "%02x".format(it) }
            val managedDir = File(ctx.filesDir, "managed/compliance").apply { mkdirs() }
            val tempFile = File(managedDir, "mdm_$prefix.json.tmp")
            val destFile = File(managedDir, "mdm_$prefix.json")
            ctx.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(tempFile).use { output ->
                    val buffer = ByteArray(8192)
                    var total = 0L
                    while (true) {
                        val read = input.read(buffer)
                        if (read <= 0) break
                        total += read
                        require(total <= MAX_COMPLIANCE_PACK_BYTES) {
                            "Managed compliance pack exceeds $MAX_COMPLIANCE_PACK_BYTES bytes"
                        }
                        output.write(buffer, 0, read)
                    }
                }
            } ?: return@runCatching null

            if (destFile.exists()) {
                destFile.delete()
            }
            if (!tempFile.renameTo(destFile)) {
                tempFile.copyTo(destFile, overwrite = true)
                tempFile.delete()
            }
            destFile.absolutePath
        }.getOrNull()
    }

    companion object {
        private const val MAX_TEMPLATE_BYTES = 32L * 1024L * 1024L
        private const val MAX_COMPLIANCE_PACK_BYTES = 1L * 1024L * 1024L
    }
}
