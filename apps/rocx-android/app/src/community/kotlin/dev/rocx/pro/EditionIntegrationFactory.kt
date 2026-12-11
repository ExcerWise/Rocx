package dev.rocx.pro

import android.content.Context
import androidx.compose.runtime.Composable
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidAuditSink
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidPolicyConfig

/**
 * Community flavor factory providing a zero-overhead no-op [EditionIntegration].
 */
object EditionIntegrationFactory {
    fun create(context: Context): EditionIntegration = CommunityEditionIntegration()
}

private class CommunityEditionIntegration : EditionIntegration {
    private val defaultPolicy = MdmRestrictionsParser.defaultPolicy(forceAirgapped = false)

    override fun auditSink(): AndroidAuditSink? = null

    override fun startMdmObservation(onPolicyChanged: (AndroidPolicyConfig) -> Unit) = Unit

    override fun stopMdmObservation() = Unit

    override fun currentPolicy(): AndroidPolicyConfig = defaultPolicy

    override fun isExternalNetworkBlocked(): Boolean = false

    override fun canExportAuditLog(): Boolean = false

    override fun exportAuditLogJsonl(): ByteArray = ByteArray(0)

    override fun verifyAuditChain(): AuditChainCheckResult =
        AuditChainCheckResult(valid = true, entryCount = 0)

    override fun hasEditionActions(): Boolean = false

    override fun openActionsSheet(initialActionId: String?) = Unit

    override fun onBadgeClicked(actionId: String?) = Unit

    @Composable
    override fun RenderActionsSheet(
        runtime: AndroidAppRuntime?,
        doc: AndroidDocumentHandle?,
        onDocumentReloaded: () -> Unit,
        onShowMessage: (String) -> Unit,
    ) = Unit
}
