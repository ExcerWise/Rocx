package dev.rocx.dialogs

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import dev.rocx.BuildConfig
import dev.rocx.R
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/**
 * Pure JSON payload builders for Android Zotero command invocations (testable on JVM).
 */
object ZoteroCommandPayloads {
    private fun quote(value: String): String = buildString(value.length + 2) {
        append('"')
        for (ch in value) {
            when (ch) {
                '\\' -> append("\\\\")
                '"' -> append("\\\"")
                '\b' -> append("\\b")
                '\u000C' -> append("\\f")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> if (ch < ' ') {
                    append("\\u")
                    append(ch.code.toString(16).padStart(4, '0'))
                } else {
                    append(ch)
                }
            }
        }
        append('"')
    }

    fun configureWebApi(
        enabled: Boolean,
        webUserId: String,
        apiKey: String? = null,
        clearApiKey: Boolean = false,
        defaultStyleId: String = "http://www.zotero.org/styles/apa",
        defaultLocale: String = "en-US",
    ): String = buildString {
        append("{\"enabled\":").append(enabled)
        append(",\"mode\":\"webApi\"")
        append(",\"webUserId\":").append(quote(webUserId.trim()))
        append(",\"defaultStyleId\":").append(quote(defaultStyleId.trim()))
        append(",\"defaultLocale\":").append(quote(defaultLocale.trim()))
        if (clearApiKey) {
            append(",\"clearApiKey\":true")
        } else if (!apiKey.isNullOrBlank()) {
            append(",\"apiKey\":").append(quote(apiKey.trim()))
        }
        append('}')
    }

    fun setDocumentPrefs(
        styleId: String,
        locale: String,
        noteType: String,
    ): String = buildString {
        append("{\"styleId\":").append(quote(styleId.trim()))
        append(",\"locale\":").append(quote(locale.trim()))
        append(",\"noteType\":").append(quote(noteType))
        append(",\"reformat\":true}")
    }

    fun search(query: String): String = buildString {
        append("{\"query\":").append(quote(query.trim()))
        append(",\"includeDocumentCache\":true}")
    }
}

@Composable
internal fun ZoteroDialogContent(
    dialog: ActiveTabletDialog,
    dispatchCommand: CommandDispatcher,
    onOpenDialog: (ActiveTabletDialog) -> Unit,
    isExternalNetworkBlocked: Boolean,
    onDismiss: () -> Unit,
) {
    when (dialog) {
        is ActiveTabletDialog.ZoteroCitation -> ZoteroCitationDialog(
            dispatchCommand = dispatchCommand,
            onOpenSettings = { onOpenDialog(ActiveTabletDialog.ZoteroSettings) },
            isExternalNetworkBlocked = isExternalNetworkBlocked,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.ZoteroPrefs -> ZoteroPrefsDialog(
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.ZoteroUnlinkConfirm -> ZoteroUnlinkConfirmDialog(
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.ZoteroSettings -> ZoteroSettingsDialog(
            dispatchCommand = dispatchCommand,
            isExternalNetworkBlocked = isExternalNetworkBlocked,
            onDismiss = onDismiss,
        )
        else -> Unit
    }
}

@Composable
private fun ZoteroCitationDialog(
    dispatchCommand: CommandDispatcher,
    onOpenSettings: () -> Unit,
    isExternalNetworkBlocked: Boolean,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var query by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var selected by remember { mutableStateOf<JSONObject?>(null) }
    var locator by remember { mutableStateOf("") }
    var prefix by remember { mutableStateOf("") }
    var suffix by remember { mutableStateOf("") }
    var suppressAuthor by remember { mutableStateOf(false) }
    var statusText by remember { mutableStateOf<String?>(null) }
    val blockReason = ZoteroNetworkPolicy.webApiBlockReason(
        isAirgappedBuild = BuildConfig.IS_AIRGAPPED,
        policyBlockExternalNetwork = isExternalNetworkBlocked,
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.zotero_citation_title)) },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (blockReason != null) {
                    Surface(color = MaterialTheme.colorScheme.secondaryContainer) {
                        Text(
                            text = blockReason,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(8.dp),
                        )
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        label = { Text(stringResource(R.string.zotero_search_label)) },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    Button(onClick = {
                        scope.launch {
                            dispatchCommand("zotero.search", ZoteroCommandPayloads.search(query))
                                .onSuccess { raw ->
                                    val arr = JSONObject(raw).optJSONArray("items") ?: JSONArray()
                                    val list = buildList {
                                        for (i in 0 until arr.length()) {
                                            add(arr.getJSONObject(i))
                                        }
                                    }
                                    results = list
                                    if (list.isEmpty()) statusText = "No matching references found."
                                }
                                .onFailure { statusText = it.message }
                        }
                    }) {
                        Text(stringResource(R.string.zotero_search_button))
                    }
                }
                results.forEach { item ->
                    val title = item.optString("title", "Untitled")
                    val year = item.optString("year", "")
                    OutlinedButton(
                        onClick = { selected = item },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (year.isNotEmpty()) "$title ($year)" else title)
                    }
                }
                if (selected != null) {
                    OutlinedTextField(
                        value = prefix,
                        onValueChange = { prefix = it },
                        label = { Text(stringResource(R.string.zotero_prefix)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = locator,
                        onValueChange = { locator = it },
                        label = { Text(stringResource(R.string.zotero_locator)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = suffix,
                        onValueChange = { suffix = it },
                        label = { Text(stringResource(R.string.zotero_suffix)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = suppressAuthor, onCheckedChange = { suppressAuthor = it })
                        Text(stringResource(R.string.zotero_suppress_author))
                    }
                }
                statusText?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall)
                }
                TextButton(onClick = onOpenSettings) {
                    Text(stringResource(R.string.zotero_settings_title))
                }
            }
        },
        confirmButton = {
            Button(
                enabled = selected != null,
                onClick = {
                    val item = selected ?: return@Button
                    val citItem = JSONObject().apply {
                        put("id", 1)
                        put("uris", JSONArray().put(item.optString("uri")))
                        put("itemData", item.optJSONObject("cslJson") ?: JSONObject())
                        if (prefix.isNotEmpty()) put("prefix", prefix)
                        if (locator.isNotBlank()) {
                            put("locator", locator.trim())
                            put("label", "page")
                        }
                        if (suffix.isNotEmpty()) put("suffix", suffix)
                        if (suppressAuthor) put("suppressAuthor", true)
                    }
                    val payload = JSONObject().put("items", JSONArray().put(citItem)).toString()
                    scope.launch {
                        dispatchCommand("zotero.insertCitation", payload)
                            .onSuccess { onDismiss() }
                            .onFailure { statusText = it.message }
                    }
                },
            ) {
                Text(stringResource(R.string.zotero_insert_citation))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.zotero_cancel))
            }
        },
    )
}

@Composable
private fun ZoteroPrefsDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var styleId by remember { mutableStateOf("http://www.zotero.org/styles/apa") }
    var locale by remember { mutableStateOf("en-US") }
    var noteType by remember { mutableStateOf("footnotes") }
    var errorText by remember { mutableStateOf<String?>(null) }
    val styles = listOf(
        "http://www.zotero.org/styles/apa" to "APA 7th edition",
        "http://www.zotero.org/styles/ieee" to "IEEE",
        "http://www.zotero.org/styles/chicago-note-bibliography" to "Chicago (Note)",
        "http://www.zotero.org/styles/modern-language-association" to "MLA",
        "http://www.zotero.org/styles/harvard-cite-them-right" to "Harvard",
        "http://www.zotero.org/styles/vancouver" to "Vancouver",
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.zotero_prefs_title)) },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                styles.forEach { (id, label) ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        RadioButton(selected = styleId == id, onClick = { styleId = id })
                        Text(label)
                    }
                }
                OutlinedTextField(
                    value = locale,
                    onValueChange = { locale = it },
                    label = { Text(stringResource(R.string.zotero_locale)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    RadioButton(selected = noteType == "footnotes", onClick = { noteType = "footnotes" })
                    Text(stringResource(R.string.zotero_footnotes))
                    RadioButton(selected = noteType == "endnotes", onClick = { noteType = "endnotes" })
                    Text(stringResource(R.string.zotero_endnotes))
                }
                errorText?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            Button(onClick = {
                scope.launch {
                    dispatchCommand(
                        "zotero.setDocumentPrefs",
                        ZoteroCommandPayloads.setDocumentPrefs(styleId, locale, noteType),
                    )
                        .onSuccess { onDismiss() }
                        .onFailure { errorText = it.message }
                }
            }) {
                Text(stringResource(R.string.zotero_apply))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.zotero_cancel))
            }
        },
    )
}

@Composable
private fun ZoteroUnlinkConfirmDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.zotero_unlink_title)) },
        text = { Text(stringResource(R.string.zotero_unlink_warning)) },
        confirmButton = {
            Button(onClick = {
                scope.launch {
                    dispatchCommand("zotero.unlinkCitations", "{}")
                    onDismiss()
                }
            }) {
                Text(stringResource(R.string.zotero_unlink_confirm))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.zotero_cancel))
            }
        },
    )
}

@Composable
private fun ZoteroSettingsDialog(
    dispatchCommand: CommandDispatcher,
    isExternalNetworkBlocked: Boolean,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val stored = remember { ZoteroKeyStore.loadSettings(context) }
    var enabled by remember { mutableStateOf(stored.enabled) }
    var webUserId by remember { mutableStateOf(stored.webUserId) }
    var apiKeyInput by remember { mutableStateOf("") }
    var hasStoredKey by remember { mutableStateOf(stored.hasApiKey) }
    var statusText by remember { mutableStateOf<String?>(null) }
    val blockReason = ZoteroNetworkPolicy.webApiBlockReason(
        isAirgappedBuild = BuildConfig.IS_AIRGAPPED,
        policyBlockExternalNetwork = isExternalNetworkBlocked,
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.zotero_settings_title)) },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (blockReason != null) {
                    Surface(color = MaterialTheme.colorScheme.secondaryContainer) {
                        Text(blockReason, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(8.dp))
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(
                        checked = enabled,
                        enabled = blockReason == null,
                        onCheckedChange = { enabled = it },
                    )
                    Text(stringResource(R.string.zotero_enable_web_api))
                }
                OutlinedTextField(
                    value = webUserId,
                    onValueChange = { webUserId = it },
                    label = { Text(stringResource(R.string.zotero_web_user_id)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = apiKeyInput,
                    onValueChange = { apiKeyInput = it },
                    label = { Text(stringResource(R.string.zotero_web_api_key)) },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = {
                        ZoteroKeyStore.clearApiKey(context)
                        hasStoredKey = false
                        apiKeyInput = ""
                        scope.launch {
                            dispatchCommand(
                                "zotero.configure",
                                ZoteroCommandPayloads.configureWebApi(enabled, webUserId, clearApiKey = true),
                            )
                        }
                    }) {
                        Text(stringResource(R.string.zotero_clear_key))
                    }
                    OutlinedButton(onClick = {
                        val keyToUse = apiKeyInput.trim().ifEmpty { ZoteroKeyStore.loadApiKey(context) }
                        scope.launch {
                            dispatchCommand(
                                "zotero.configure",
                                ZoteroCommandPayloads.configureWebApi(enabled, webUserId, apiKey = keyToUse),
                            )
                            dispatchCommand("zotero.status", "{}")
                                .onSuccess { raw -> statusText = JSONObject(raw).optString("state", raw) }
                                .onFailure { statusText = it.message }
                        }
                    }) {
                        Text(stringResource(R.string.zotero_test_connection))
                    }
                }
                if (hasStoredKey) {
                    Text(
                        stringResource(R.string.zotero_key_stored),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                statusText?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            Button(onClick = {
                ZoteroKeyStore.saveSettings(
                    context,
                    stored.copy(enabled = enabled, webUserId = webUserId),
                )
                if (apiKeyInput.isNotBlank()) {
                    ZoteroKeyStore.saveApiKey(context, apiKeyInput)
                    hasStoredKey = true
                }
                val finalKey = ZoteroKeyStore.loadApiKey(context)
                apiKeyInput = ""
                scope.launch {
                    dispatchCommand(
                        "zotero.configure",
                        ZoteroCommandPayloads.configureWebApi(enabled, webUserId, apiKey = finalKey),
                    )
                    onDismiss()
                }
            }) {
                Text(stringResource(R.string.zotero_save))
            }
        },
        dismissButton = {
            TextButton(onClick = {
                apiKeyInput = ""
                onDismiss()
            }) {
                Text(stringResource(R.string.zotero_cancel))
            }
        },
    )
}
