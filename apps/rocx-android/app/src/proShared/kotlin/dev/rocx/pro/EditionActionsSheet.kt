package dev.rocx.pro

import java.io.File
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.ui.AscenderSafeText
import dev.rocx.ui.BorderedScrollList
import dev.rocx.ui.ScrollbarContainer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidEditionActionDescriptor
import uniffi.rocx_android.AndroidEditionActionField
import uniffi.rocx_android.AndroidEditionActionOutcome

/**
 * Dynamic Material 3 bottom sheet rendering Pro edition actions (`runtime.uiActions(doc)`),
 * with PKCS#12 document signing, managed export and audit verification,
 * and document reload propagation when `outcome.reloadedDocument` is true.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun EditionActionsSheet(
    runtime: AndroidAppRuntime?,
    doc: AndroidDocumentHandle?,
    initialActionId: String?,
    editionIntegration: EditionIntegration,
    onDismiss: () -> Unit,
    onDocumentReloaded: () -> Unit,
    onShowMessage: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    var actions by remember { mutableStateOf<List<AndroidEditionActionDescriptor>>(emptyList()) }
    var selectedActionId by remember(initialActionId) { mutableStateOf(initialActionId) }
    val fieldValues = remember { mutableStateMapOf<String, String>() }

    var isSubmitting by remember { mutableStateOf(false) }
    var statusMessage by remember { mutableStateOf<String?>(null) }
    var isErrorStatus by remember { mutableStateOf(false) }
    var outcomeDetails by remember { mutableStateOf<List<String>>(emptyList()) }

    var stagedOutput by remember { mutableStateOf<File?>(null) }
    var pendingPkcs12Bytes by remember { mutableStateOf<ByteArray?>(null) }
    var pkcs12Password by remember { mutableStateOf("") }
    var showPkcs12PasswordPrompt by remember { mutableStateOf(false) }
    var auditCheck by remember { mutableStateOf(editionIntegration.verifyAuditChain()) }

    fun seedFieldDefaults(descriptor: AndroidEditionActionDescriptor?) {
        pendingPkcs12Bytes?.fill(0)
        pendingPkcs12Bytes = null
        pkcs12Password = ""
        showPkcs12PasswordPrompt = false
        fieldValues.clear()
        descriptor?.fields?.forEach { field ->
            fieldValues[field.id] = field.defaultValue
        }
        statusMessage = null
        isErrorStatus = false
        outcomeDetails = emptyList()
    }

    LaunchedEffect(runtime, doc) {
        if (runtime == null || doc == null) {
            actions = emptyList()
            return@LaunchedEffect
        }
        val loaded = withContext(Dispatchers.IO) {
            runCatching { runtime.uiActions(doc) }.getOrDefault(emptyList())
        }
        actions = loaded
        val preferred = loaded.firstOrNull { it.id == selectedActionId } ?: loaded.firstOrNull()
        selectedActionId = preferred?.id
        seedFieldDefaults(preferred)
        auditCheck = withContext(Dispatchers.IO) { editionIntegration.verifyAuditChain() }
    }

    val selectedAction = actions.firstOrNull { it.id == selectedActionId }

    val saveOutput = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/octet-stream"),
    ) { uri ->
        val file = stagedOutput ?: return@rememberLauncherForActivityResult
        stagedOutput = null
        scope.launch {
            withContext(Dispatchers.IO) {
                try {
                    if (uri != null) {
                        val destination = context.contentResolver.openOutputStream(uri, "wt")
                            ?: throw java.io.IOException("Unable to open destination")
                        destination.use { out -> file.inputStream().use { it.copyTo(out) } }
                    }
                    Result.success(Unit)
                } catch (e: java.io.IOException) {
                    Result.failure<Unit>(e)
                } catch (e: SecurityException) {
                    Result.failure<Unit>(e)
                } finally {
                    file.delete()
                }
            }.onFailure { error ->
                isErrorStatus = true
                statusMessage = error.message ?: "Export failed"
            }
        }
    }

    val exportAuditLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/x-ndjson"),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val bytes = editionIntegration.exportAuditLogJsonl()
                    context.contentResolver.openOutputStream(uri)?.use { out ->
                        out.write(bytes)
                        out.flush()
                    } ?: error("Unable to open output stream for audit export")
                    bytes.size
                }
            }
            result.onSuccess { byteCount ->
                isErrorStatus = false
                val msg = "Exported SHA-256 hash-chained audit log ($byteCount bytes)."
                statusMessage = msg
                onShowMessage(msg)
            }.onFailure { err ->
                isErrorStatus = true
                statusMessage = "Audit log export failed: ${err.message}"
            }
        }
    }

    fun applyPkcs12Summary(summary: Pkcs12BundleSummary, bytes: ByteArray, password: CharArray) {
        fieldValues["cert_path"] = "Selected PKCS#12"
        fieldValues["password"] = String(password)
        showPkcs12PasswordPrompt = false
        pendingPkcs12Bytes = bytes
        pkcs12Password = ""
        isErrorStatus = false
        statusMessage = "Loaded PKCS#12 credential (${summary.commonName}, ${summary.keyAlgorithm})."
    }

    val pkcs12PickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val loadedBytes = withContext(Dispatchers.IO) {
                runCatching {
                    context.contentResolver.openInputStream(uri)?.use { input ->
                        val bytes = input.readNBytes(4 * 1024 * 1024 + 1)
                        require(bytes.size <= 4 * 1024 * 1024) { "PKCS#12 exceeds 4 MiB" }
                        bytes
                    }
                        ?: error("Unable to read selected PKCS#12 file")
                }
            }
            loadedBytes.onSuccess { bytes ->
                val noPassResult = withContext(Dispatchers.IO) {
                    KeyChainSigner.validatePkcs12(bytes, CharArray(0))
                }
                noPassResult.onSuccess { summary ->
                    applyPkcs12Summary(summary, bytes, CharArray(0))
                }.onFailure {
                    pendingPkcs12Bytes = bytes
                    pkcs12Password = ""
                    showPkcs12PasswordPrompt = true
                    isErrorStatus = false
                    statusMessage = "Enter PKCS#12 passphrase to unlock credential."
                }
            }.onFailure { err ->
                isErrorStatus = true
                statusMessage = "Failed to read PKCS#12 file: ${err.message}"
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 340.dp, max = 660.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    AscenderSafeText(
                        text = "Enterprise & Compliance Actions",
                        fontSize = 18.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    AscenderSafeText(
                        text = if (editionIntegration.isExternalNetworkBlocked()) {
                            "Offline / network-restricted policy active"
                        } else {
                            "Rocx Pro compliance, encryption, signing & audit tools"
                        },
                        fontSize = 12.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(onClick = onDismiss) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = "Close",
                    )
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            ScrollbarContainer(
                modifier = Modifier
                    .weight(1f, fill = false)
                    .fillMaxWidth(),
                contentPadding = PaddingValues(horizontal = 20.dp, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (actions.isEmpty()) {
                    AscenderSafeText(
                        text = "Open a document session to run enterprise compliance actions.",
                        fontSize = 14.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        actions.forEach { action ->
                            val selected = action.id == selectedAction?.id
                            ActionSelectorChip(
                                label = action.label,
                                selected = selected,
                                onClick = {
                                    selectedActionId = action.id
                                    seedFieldDefaults(action)
                                },
                            )
                        }
                    }
                }

                if (selectedAction != null) {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(10.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            AscenderSafeText(
                                text = "${selectedAction.category.uppercase()} • ${selectedAction.label}",
                                fontSize = 13.sp,
                                fontWeight = FontWeight.SemiBold,
                            )
                            AscenderSafeText(
                                text = selectedAction.description,
                                fontSize = 13.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }

                    if (selectedAction.id == ACTION_SIGN_X509) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            OutlinedButton(
                                enabled = !isSubmitting,
                                onClick = {
                                    pkcs12PickerLauncher.launch(
                                        arrayOf(
                                            "application/x-pkcs12",
                                            "application/octet-stream",
                                            "*/*",
                                        ),
                                    )
                                },
                                modifier = Modifier.heightIn(min = 40.dp),
                            ) {
                                AscenderSafeText("Load PKCS#12 (.p12 / .pfx)...", fontSize = 13.sp)
                            }
                        }

                        if (showPkcs12PasswordPrompt && pendingPkcs12Bytes != null) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                OutlinedTextField(
                                    value = pkcs12Password,
                                    onValueChange = { pkcs12Password = it },
                                    label = { AscenderSafeText("PKCS#12 Passphrase", fontSize = 12.sp) },
                                    visualTransformation = PasswordVisualTransformation(),
                                    singleLine = true,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedButton(
                                    onClick = {
                                        val bytes = pendingPkcs12Bytes ?: return@OutlinedButton
                                        val chars = pkcs12Password.toCharArray()
                                        scope.launch {
                                            val res = withContext(Dispatchers.IO) {
                                                KeyChainSigner.validatePkcs12(bytes, chars)
                                            }
                                            res.onSuccess { summary ->
                                                applyPkcs12Summary(summary, bytes, chars)
                                            }.onFailure { err ->
                                                isErrorStatus = true
                                                statusMessage = "Invalid PKCS#12 passphrase: ${err.message}"
                                            }
                                        }
                                    },
                                    modifier = Modifier.heightIn(min = 48.dp),
                                ) {
                                    AscenderSafeText("Unlock", fontSize = 13.sp)
                                }
                            }
                        }
                    }

                    if (selectedAction.id == ACTION_AUDIT_SUMMARY) {
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(10.dp),
                            color = if (auditCheck.valid) {
                                MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.5f)
                            } else {
                                MaterialTheme.colorScheme.errorContainer
                            },
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    AscenderSafeText(
                                        text = if (auditCheck.valid) {
                                            "SHA-256 Audit Chain: Intact (${auditCheck.entryCount} entries)"
                                        } else {
                                            "SHA-256 Audit Chain Warning: ${auditCheck.reason ?: "Tamper detected"}"
                                        },
                                        fontSize = 13.sp,
                                        fontWeight = FontWeight.Medium,
                                    )
                                }
                                Spacer(modifier = Modifier.width(8.dp))
                                OutlinedButton(
                                    enabled = !isSubmitting && editionIntegration.canExportAuditLog(),
                                    onClick = { exportAuditLauncher.launch("rocx-audit-log.jsonl") },
                                    modifier = Modifier.heightIn(min = 38.dp),
                                ) {
                                    AscenderSafeText("Export Audit Log (.jsonl)", fontSize = 12.sp)
                                }
                            }
                        }
                    }

                    selectedAction.fields.forEach { field ->
                        if (selectedAction.id == ACTION_SIGN_X509 && field.id in setOf("cert_path", "password", "key_path")) {
                            return@forEach
                        }
                        DynamicActionFieldInput(
                            field = field,
                            value = fieldValues[field.id] ?: field.defaultValue,
                            onValueChange = { next -> fieldValues[field.id] = next },
                        )
                    }
                }

                if (!statusMessage.isNullOrBlank()) {
                    AscenderSafeText(
                        text = statusMessage.orEmpty(),
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Medium,
                        color = if (isErrorStatus) {
                            MaterialTheme.colorScheme.error
                        } else {
                            MaterialTheme.colorScheme.primary
                        },
                    )
                }

                if (outcomeDetails.isNotEmpty()) {
                    BorderedScrollList(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(170.dp),
                        isEmpty = false,
                    ) {
                        items(outcomeDetails) { detailLine ->
                            AscenderSafeText(
                                text = detailLine,
                                fontSize = 12.sp,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 6.dp),
                            )
                            HorizontalDivider(
                                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f),
                            )
                        }
                    }
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(
                    onClick = onDismiss,
                    enabled = !isSubmitting,
                    modifier = Modifier.heightIn(min = 42.dp),
                ) {
                    AscenderSafeText("Close", fontSize = 14.sp)
                }

                if (selectedAction != null && runtime != null && doc != null) {
                    val missingRequired = selectedAction.fields.any { field ->
                        field.required && (fieldValues[field.id] ?: field.defaultValue).isBlank()
                    }
                    Button(
                        enabled = !isSubmitting && !missingRequired && stagedOutput == null && !showPkcs12PasswordPrompt,
                        onClick = {
                            isSubmitting = true
                            scope.launch {
                                val values = fieldValues.toMutableMap()
                                val credential = if (selectedAction.id == ACTION_SIGN_X509) pendingPkcs12Bytes else null
                                val outputName = values["output_path"]?.takeIf { it.isNotBlank() }?.let { File(it).name }
                                val execResult = withContext(Dispatchers.IO) {
                                    runCatching {
                                        val output = outputName?.let {
                                            val extension = it.substringAfterLast('.', "").lowercase()
                                            require(extension.matches(Regex("[a-z0-9]{1,8}"))) { "Enter a filename with an extension" }
                                            File(context.filesDir.canonicalFile, "export-${java.util.UUID.randomUUID()}.$extension")
                                        }
                                        if (output != null) values["output_path"] = output.absolutePath
                                        val key = credential?.let { File.createTempFile("rocx-", ".p12", context.filesDir.canonicalFile) }
                                        try {
                                            if (key != null && credential != null) {
                                                key.writeBytes(credential)
                                                values["cert_path"] = key.absolutePath
                                            }
                                            val outcome: AndroidEditionActionOutcome = runtime.executeUiAction(
                                                doc = doc,
                                                actionId = selectedAction.id,
                                                valuesJson = buildActionValuesJson(selectedAction.fields, values),
                                            )
                                            outcome to output?.takeIf { it.isFile }
                                        } catch (failure: Throwable) {
                                            output?.delete()
                                            throw failure
                                        } finally {
                                            key?.delete()
                                        }
                                    }
                                }

                                execResult.onSuccess { (outcome, output) ->
                                    if (output != null && outputName != null) {
                                        stagedOutput = output
                                        saveOutput.launch(outputName)
                                    }
                                    isErrorStatus = false
                                    statusMessage = outcome.statusMessage
                                    outcomeDetails = outcome.details
                                    auditCheck = withContext(Dispatchers.IO) {
                                        editionIntegration.verifyAuditChain()
                                    }
                                    if (outcome.reloadedDocument) {
                                        onDocumentReloaded()
                                    }
                                    onShowMessage(outcome.statusMessage)
                                }.onFailure { err ->
                                    isErrorStatus = true
                                    statusMessage = err.message ?: "Action failed"
                                }
                                isSubmitting = false
                            }
                        },
                        modifier = Modifier.heightIn(min = 42.dp),
                    ) {
                        AscenderSafeText(
                            text = if (isSubmitting) "Running..." else selectedAction.submitLabel,
                            fontSize = 14.sp,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DynamicActionFieldInput(
    field: AndroidEditionActionField,
    value: String,
    onValueChange: (String) -> Unit,
) {
    when (field.kind.trim().lowercase()) {
        "checkbox" -> {
            val checked = value.equals("true", ignoreCase = true)
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Checkbox(
                    checked = checked,
                    onCheckedChange = { onValueChange(it.toString()) },
                )
                AscenderSafeText(
                    text = field.label,
                    fontSize = 14.sp,
                    modifier = Modifier.weight(1f),
                )
            }
        }
        "select" -> {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                AscenderSafeText(
                    text = field.label,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.Medium,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    field.options.forEach { opt ->
                        ActionSelectorChip(
                            label = opt.label,
                            selected = value == opt.value,
                            onClick = { onValueChange(opt.value) },
                        )
                    }
                }
            }
        }
        "secret" -> {
            OutlinedTextField(
                value = value,
                onValueChange = onValueChange,
                label = { AscenderSafeText(field.label, fontSize = 12.sp) },
                placeholder = if (field.placeholder.isNotBlank()) {
                    { AscenderSafeText(field.placeholder, fontSize = 13.sp) }
                } else {
                    null
                },
                visualTransformation = PasswordVisualTransformation(),
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        else -> {
            OutlinedTextField(
                value = value,
                onValueChange = onValueChange,
                label = { AscenderSafeText(field.label, fontSize = 12.sp) },
                placeholder = if (field.placeholder.isNotBlank()) {
                    { AscenderSafeText(field.placeholder, fontSize = 13.sp) }
                } else {
                    null
                },
                singleLine = field.id != "certificate_pem",
                maxLines = if (field.id == "certificate_pem") 4 else 1,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

@Composable
private fun ActionSelectorChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    if (selected) {
        Button(
            onClick = onClick,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            modifier = Modifier.heightIn(min = 38.dp),
        ) {
            AscenderSafeText(label, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    } else {
        OutlinedButton(
            onClick = onClick,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            modifier = Modifier.heightIn(min = 38.dp),
        ) {
            AscenderSafeText(label, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

private fun buildActionValuesJson(
    fields: List<AndroidEditionActionField>,
    values: Map<String, String>,
): String = buildString {
    append('{')
    var first = true
    for (field in fields) {
        val raw = values[field.id] ?: field.defaultValue
        if (!first) append(',')
        first = false
        append(PureJsonCodec.escapeString(field.id))
        append(':')
        if (field.kind.equals("checkbox", ignoreCase = true)) {
            append(if (raw.equals("true", ignoreCase = true)) "true" else "false")
        } else {
            append(PureJsonCodec.escapeString(raw))
        }
    }
    append('}')
}

private const val ACTION_SIGN_X509 = "pro.signing.sign_document"
private const val ACTION_AUDIT_SUMMARY = "pro.policy.governance_status"
