package dev.rocx.pro

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.rocx.BuildConfig
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidAuditSink
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidPolicyConfig

/**
 * Pro / Pro-Airgapped flavor factory providing full MDM observation, tamper-evident
 * SHA-256 JSONL audit logging, Android KeyChain / PKCS#12 signing, and dynamic
 * enterprise action sheets.
 */
object EditionIntegrationFactory {
    fun create(context: Context): EditionIntegration = ProEditionIntegration(context)
}

private class ProEditionIntegration(
    context: Context,
) : EditionIntegration {
    private val appContext: Context = context.applicationContext ?: context
    private val auditLogExporter = AuditLogExporter(appContext)
    private val mdmObserver = MdmPolicyObserver(appContext, forceAirgapped = BuildConfig.IS_AIRGAPPED)

    private var actionsSheetVisible by mutableStateOf(false)
    private var requestedActionId by mutableStateOf<String?>(null)

    override fun auditSink(): AndroidAuditSink = auditLogExporter

    override fun startMdmObservation(onPolicyChanged: (AndroidPolicyConfig) -> Unit) {
        mdmObserver.start(onPolicyChanged)
    }

    override fun stopMdmObservation() {
        mdmObserver.stop()
    }

    override fun currentPolicy(): AndroidPolicyConfig = mdmObserver.currentPolicy()

    override fun isExternalNetworkBlocked(): Boolean =
        BuildConfig.IS_AIRGAPPED || mdmObserver.currentPolicy().blockExternalNetwork

    override fun canExportAuditLog(): Boolean = auditLogExporter.hasEntries()

    override fun exportAuditLogJsonl(): ByteArray = auditLogExporter.exportJsonlBytes()

    override fun verifyAuditChain(): AuditChainCheckResult = auditLogExporter.verifyChain()

    override fun hasEditionActions(): Boolean = true

    override fun openActionsSheet(initialActionId: String?) {
        requestedActionId = initialActionId
        actionsSheetVisible = true
    }

    override fun onBadgeClicked(actionId: String?) {
        val target = actionId?.trim()?.takeIf { it.isNotEmpty() } ?: return
        openActionsSheet(target)
    }

    @Composable
    override fun RenderActionsSheet(
        runtime: AndroidAppRuntime?,
        doc: AndroidDocumentHandle?,
        onDocumentReloaded: () -> Unit,
        onShowMessage: (String) -> Unit,
    ) {
        if (!actionsSheetVisible) return
        EditionActionsSheet(
            runtime = runtime,
            doc = doc,
            initialActionId = requestedActionId,
            editionIntegration = this,
            onDismiss = { actionsSheetVisible = false },
            onDocumentReloaded = onDocumentReloaded,
            onShowMessage = onShowMessage,
        )
    }
}
