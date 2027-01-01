package dev.rocx.dialogs

import androidx.compose.ui.res.stringResource
import androidx.compose.ui.focus.focusRequester
import dev.rocx.R
import java.util.Locale

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.BuildConfig
import dev.rocx.proofing.PackNetworkPolicy
import dev.rocx.recovery.AutoRecoverCoordinator
import dev.rocx.ui.AscenderSafeText
import kotlinx.coroutines.launch
import org.json.JSONObject
import uniffi.rocx_android.AndroidEditionLicensePrompt

/**
 * Renders any Tools, Review, or Application category [ActiveTabletDialog].
 */
@Composable
fun ToolsReviewDialogContent(
    dialog: ActiveTabletDialog,
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    aboutInfoLines: List<String> = emptyList(),
    aboutLicensePrompt: AndroidEditionLicensePrompt? = null,
    isExternalNetworkBlocked: Boolean = false,
    onDismiss: () -> Unit,
) {
    when (dialog) {
        is ActiveTabletDialog.FindReplace -> FindReplaceDialog(
            initialReplaceMode = dialog.replaceMode,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.GoTo -> GoToDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.WordCount -> WordCountDialog(
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.SpellingAndProofing -> SpellingAndProofingDialog(
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            isExternalNetworkBlocked = isExternalNetworkBlocked,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.LanguageAndLocale -> LanguageAndLocaleDialog(
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.ComplianceCheck -> ComplianceCheckDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.CompareDocuments -> CompareDocumentsDialog(
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.MasterDocumentWizard -> MasterDocumentWizardDialog(
            state = state,
            callbacks = callbacks,
            dispatchCommand = dispatchCommand,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.RedactionAndPrivacy -> RedactionAndPrivacyDialog(dispatchCommand, callbacks, onDismiss)
        is ActiveTabletDialog.ProtectDocument -> ProtectDocumentDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.SaveNamedVersion -> SaveNamedVersionDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.LossWarning -> LossWarningDialog(
            formatId = dialog.formatId,
            targetDisplayName = dialog.targetDisplayName,
            callbacks = callbacks,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.DocumentProperties -> DocumentPropertiesDialog(dispatchCommand, onDismiss)
        is ActiveTabletDialog.Settings -> SettingsDialog(state, callbacks, dispatchCommand, onDismiss)
        is ActiveTabletDialog.About -> AboutDialog(
            state = state,
            callbacks = callbacks,
            aboutInfoLines = aboutInfoLines,
            aboutLicensePrompt = aboutLicensePrompt,
            onDismiss = onDismiss,
        )
        is ActiveTabletDialog.RecoveryPrompt -> RecoveryPromptDialog(state, callbacks, onDismiss)
        is ActiveTabletDialog.UnsavedChangesPrompt -> UnsavedChangesPromptDialog(state, callbacks, onDismiss)
        else -> Unit
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FindReplaceDialog(
    initialReplaceMode: Boolean,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var replaceMode by remember { mutableStateOf(initialReplaceMode) }
    var query by remember { mutableStateOf("") }
    var replacement by remember { mutableStateOf("") }
    var matchCase by remember { mutableStateOf(false) }
    var wholeWord by remember { mutableStateOf(false) }
    var useRegex by remember { mutableStateOf(false) }
    var searchComments by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = if (replaceMode) "Find and Replace" else "Find",
        subtitle = "Search or replace across the active document",
        onDismiss = onDismiss,
        confirmLabel = "Find Next",
        confirmEnabled = query.isNotEmpty(),
        dismissLabel = "Close",
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            if (replaceMode) {
                ActionTextButton(
                    label = "Replace",
                    enabled = query.isNotEmpty(),
                    onClick = {
                        scope.launch {
                            val payload = JsonPayloadBuilder.obj(
                                "query" to query,
                                "replacement" to replacement,
                                "matchCase" to matchCase,
                                "wholeWord" to wholeWord,
                                "matchMode" to if (useRegex) "regex" else "plain",
                                "scope" to if (searchComments) "comments" else "document",
                            )
                            dispatchCommand("doc.replace", payload).onSuccess { raw ->
                                isError = false
                                status = parseFindStatus(raw, isReplace = true)
                            }.onFailure { err ->
                                isError = true
                                status = err.message
                            }
                        }
                    },
                )
                ActionTextButton(
                    label = "Replace All",
                    enabled = query.isNotEmpty(),
                    onClick = {
                        scope.launch {
                            val payload = JsonPayloadBuilder.obj(
                                "query" to query,
                                "replacement" to replacement,
                                "matchCase" to matchCase,
                                "wholeWord" to wholeWord,
                                "matchMode" to if (useRegex) "regex" else "plain",
                                "scope" to if (searchComments) "comments" else "document",
                            )
                            dispatchCommand("doc.replaceAll", payload).onSuccess { raw ->
                                isError = false
                                status = parseFindStatus(raw, isReplaceAll = true)
                            }.onFailure { err ->
                                isError = true
                                status = err.message
                            }
                        }
                    },
                )
            }
        },
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "query" to query,
                    "matchCase" to matchCase,
                    "wholeWord" to wholeWord,
                    "matchMode" to if (useRegex) "regex" else "plain",
                    "scope" to if (searchComments) "comments" else "document",
                )
                dispatchCommand("doc.find", payload).onSuccess { raw ->
                    isError = false
                    status = parseFindStatus(raw)
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("Find", !replaceMode, { replaceMode = false })
            DialogChipButton("Replace", replaceMode, { replaceMode = true })
        }
        OutlinedTextField(
            value = query,
            onValueChange = { query = it },
            label = { Text("Find What", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        if (replaceMode) {
            OutlinedTextField(
                value = replacement,
                onValueChange = { replacement = it },
                label = { Text("Replace With", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = matchCase, onCheckedChange = { matchCase = it })
                DialogRowLabel("Match case")
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = wholeWord, onCheckedChange = { wholeWord = it })
                DialogRowLabel("Whole words")
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = useRegex, onCheckedChange = { useRegex = it })
                DialogRowLabel("Regex")
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = searchComments, onCheckedChange = { searchComments = it })
                DialogRowLabel("Comments")
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun GoToDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var kind by remember { mutableStateOf("page") }
    var targetValue by remember { mutableStateOf("1") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    fun navigate(direction: String?) {
        scope.launch {
            val payload = when {
                direction != null -> JsonPayloadBuilder.obj("kind" to kind, "direction" to direction)
                kind == "bookmark" -> JsonPayloadBuilder.obj("kind" to kind, "name" to targetValue.trim())
                else -> JsonPayloadBuilder.obj("kind" to kind, "value" to targetValue.trim())
            }
            dispatchCommand("nav.goTo", payload).onSuccess {
                onDismiss()
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    TabletDialogFrame(
        title = "Go To",
        subtitle = "Jump to a page, line, section, bookmark, table, or heading",
        onDismiss = onDismiss,
        confirmLabel = "Go To",
        dismissLabel = "Close",
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            ActionTextButton("Previous", onClick = { navigate("prev") })
            ActionTextButton("Next", onClick = { navigate("next") })
        },
        onConfirm = { navigate(null) },
    ) {
        DialogSectionLabel("Go to what")
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
                "page" to "Page",
                "line" to "Line",
                "section" to "Section",
                "bookmark" to "Bookmark",
                "table" to "Table",
                "heading" to "Heading",
                "footnote" to "Footnote",
            ).forEach { (id, lbl) ->
                DialogChipButton(lbl, kind == id, { kind = id })
            }
        }
        OutlinedTextField(
            value = targetValue,
            onValueChange = { targetValue = it },
            label = {
                Text(
                    if (kind == "bookmark") "Bookmark Name" else "Number or Relative (+1 / -1)",
                    lineHeight = 18.sp,
                )
            },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

private data class WordCountMetrics(
    val pages: Int = 0,
    val words: Int = 0,
    val charsNoSpaces: Int = 0,
    val charsWithSpaces: Int = 0,
    val paragraphs: Int = 0,
    val lines: Int = 0,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun WordCountDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var includeNotes by remember { mutableStateOf(true) }
    var selectedMethod by remember(state.wordCountMethodId) {
        mutableStateOf(WordCountMethodOption.fromId(state.wordCountMethodId))
    }
    var metrics by remember { mutableStateOf(WordCountMetrics()) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    fun refresh(withNotes: Boolean, method: WordCountMethodOption) {
        scope.launch {
            dispatchCommand(
                "doc.wordCount",
                JsonPayloadBuilder.obj(
                    "includeNotes" to withNotes,
                    "method" to method.id,
                ),
            ).onSuccess { raw ->
                metrics = parseWordCountMetrics(raw)
                isError = false
                if (status?.startsWith("Failed") == true) {
                    status = null
                }
            }.onFailure { err ->
                status = err.message ?: "Failed to compute word count"
                isError = true
            }
        }
    }

    LaunchedEffect(includeNotes, selectedMethod) { refresh(includeNotes, selectedMethod) }

    val savedMethod = WordCountMethodOption.fromId(state.wordCountMethodId)

    TabletDialogFrame(
        title = "Word Count",
        subtitle = "Document statistics",
        onDismiss = onDismiss,
        confirmLabel = null,
        dismissLabel = "Close",
        statusMessage = status,
        isErrorStatus = isError,
    ) {
        AscenderSafeText(
            text = "Counting method",
            fontSize = 13.sp,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            WordCountMethodOption.entries.forEach { method ->
                val isSelected = method == selectedMethod
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = if (isSelected) {
                        MaterialTheme.colorScheme.primaryContainer
                    } else {
                        MaterialTheme.colorScheme.surface
                    },
                    border = BorderStroke(
                        1.dp,
                        if (isSelected) {
                            MaterialTheme.colorScheme.primary
                        } else {
                            MaterialTheme.colorScheme.outlineVariant
                        },
                    ),
                    modifier = Modifier.clickable {
                        selectedMethod = method
                        status = null
                        isError = false
                    },
                ) {
                    AscenderSafeText(
                        text = method.label,
                        fontSize = 12.sp,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                        color = if (isSelected) {
                            MaterialTheme.colorScheme.onPrimaryContainer
                        } else {
                            MaterialTheme.colorScheme.onSurface
                        },
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    )
                }
            }
        }
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                text = selectedMethod.description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
        }
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
            modifier = Modifier.fillMaxWidth(),
        ) {
            AscenderSafeText(
                text = "Current default: ${savedMethod.label}",
                fontSize = 12.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedButton(
                enabled = selectedMethod != savedMethod,
                onClick = {
                    callbacks.onSaveWordCountMethod(selectedMethod.id)
                    status = "Saved as default."
                    isError = false
                },
            ) {
                Text("Set as Default")
            }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        StatRow("Pages", metrics.pages.toString())
        StatRow("Words", metrics.words.toString())
        StatRow("Characters (no spaces)", metrics.charsNoSpaces.toString())
        StatRow("Characters (with spaces)", metrics.charsWithSpaces.toString())
        StatRow("Paragraphs", metrics.paragraphs.toString())
        StatRow("Lines", metrics.lines.toString())
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = includeNotes, onCheckedChange = { includeNotes = it })
            DialogRowLabel("Include textboxes, footnotes and endnotes")
        }
    }
}

private data class ProofSpanUi(
    val paragraphId: Long,
    val start: Int,
    val end: Int,
    val word: String,
    val suggestions: List<String>,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SpellingAndProofingDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    isExternalNetworkBlocked: Boolean = false,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var spans by remember { mutableStateOf<List<ProofSpanUi>>(emptyList()) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }
    val networkBlockReason = PackNetworkPolicy.networkBlockReason(
        isAirgappedBuild = BuildConfig.IS_AIRGAPPED,
        policyBlockExternalNetwork = isExternalNetworkBlocked,
    )

    fun runCheck() {
        scope.launch {
            dispatchCommand("proof.checkDocument", "{}").onSuccess { raw ->
                spans = parseProofSpans(raw)
                isError = false
                status = if (spans.isEmpty()) "No spelling issues found." else "${spans.size} issue(s) found."
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    LaunchedEffect(Unit) { runCheck() }

    TabletDialogFrame(
        title = "Spelling & Proofing",
        subtitle = "Review flagged words and download offline Hunspell/MyThes packs",
        onDismiss = onDismiss,
        confirmLabel = "Re-check",
        dismissLabel = "Close",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = { runCheck() },
    ) {
        DialogSectionLabel("Flagged Words")
        StationaryBorderedLazyList(
            height = 170.dp,
            emptyText = "No spelling issues in document.",
            isEmpty = spans.isEmpty(),
        ) {
            items(spans, key = { "${it.paragraphId}:${it.start}:${it.word}" }) { span ->
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "\"${span.word}\"",
                        style = MaterialTheme.typography.bodyLarge.copy(
                            fontWeight = FontWeight.SemiBold,
                            lineHeight = 24.sp,
                        ),
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        span.suggestions.take(4).forEach { suggestion ->
                            OutlinedButton(
                                onClick = {
                                    scope.launch {
                                        val payload = JsonPayloadBuilder.obj(
                                            "paragraphId" to span.paragraphId,
                                            "start" to span.start,
                                            "end" to span.end,
                                            "replacement" to suggestion,
                                        )
                                        dispatchCommand("proof.replaceMisspelling", payload).onSuccess {
                                            runCheck()
                                        }
                                    }
                                },
                                modifier = Modifier.heightIn(min = 36.dp),
                            ) {
                                Text(suggestion, fontSize = 13.sp, lineHeight = 20.sp)
                            }
                        }
                        ActionTextButton("Ignore", onClick = {
                            scope.launch {
                                dispatchCommand(
                                    "proof.ignoreWord",
                                    JsonPayloadBuilder.obj("word" to span.word),
                                ).onSuccess { runCheck() }
                            }
                        })
                        ActionTextButton("Add to Dictionary", onClick = {
                            scope.launch {
                                dispatchCommand(
                                    "proof.addCustomWord",
                                    JsonPayloadBuilder.obj("word" to span.word),
                                ).onSuccess { runCheck() }
                            }
                        })
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }

        DialogSectionLabel("Downloadable Proofing Packs")
        if (networkBlockReason != null) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.7f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            ) {
                AscenderSafeText(
                    text = "$networkBlockReason Bundled offline proofing packs remain active.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onTertiaryContainer,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                )
            }
        }
        StationaryBorderedLazyList(
            height = 160.dp,
            emptyText = "No downloadable packs in catalog.",
            isEmpty = state.proofingPacks.isEmpty(),
        ) {
            items(state.proofingPacks, key = { it.id }) { pack ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = pack.displayName,
                            style = MaterialTheme.typography.bodyMedium.copy(
                                fontWeight = FontWeight.Medium,
                                lineHeight = 22.sp,
                            ),
                        )
                        Text(
                            text = "${pack.languageTag} • ~${pack.approxKb} KiB • ${pack.files.size} file(s)",
                            style = MaterialTheme.typography.labelMedium.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    OutlinedButton(
                        enabled = networkBlockReason == null,
                        onClick = {
                            if (networkBlockReason != null) {
                                isError = true
                                status = networkBlockReason
                            } else {
                                callbacks.onRequestPackDownload(pack)
                                isError = false
                                status = "Queued download for ${pack.displayName}."
                            }
                        },
                        modifier = Modifier.heightIn(min = 38.dp),
                    ) {
                        Text(
                            text = if (networkBlockReason == null) "Download" else "Blocked",
                            fontSize = 13.sp,
                            lineHeight = 20.sp,
                        )
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
    }
}

@Composable
private fun LanguageAndLocaleDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var selectedTag by remember { mutableStateOf(state.activeLocaleTag.ifBlank { "en-US" }) }
    var scopeMode by remember { mutableStateOf("interface") }
    var noProof by remember { mutableStateOf(false) }
    var languageQuery by remember { mutableStateOf("") }
    val displayLocale = Locale.forLanguageTag(state.activeLocaleTag)
    val languages = state.supportedLocales.associateWith { tag ->
        val locale = Locale.forLanguageTag(tag)
        val native = locale.getDisplayName(locale)
        val translated = locale.getDisplayName(displayLocale)
        if (native.equals(translated, ignoreCase = true)) native else "$native ($translated)"
    }
    val filtered = languages.keys.filter { tag ->
        tag.contains(languageQuery.trim(), ignoreCase = true) ||
            languages.getValue(tag).contains(languageQuery.trim(), ignoreCase = true)
    }.sortedBy { languages.getValue(it) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = stringResource(R.string.locale_title),
        dismissLabel = stringResource(R.string.locale_cancel),
        onDismiss = onDismiss,
        confirmLabel = stringResource(R.string.locale_apply),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            if (scopeMode == "interface") {
                callbacks.onLocaleSelected(selectedTag)
                onDismiss()
            } else scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "lang" to selectedTag,
                    "scope" to scopeMode,
                    "noProof" to noProof,
                )
                dispatchCommand("proof.setRunLanguage", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel(stringResource(R.string.locale_scope))
        DialogChipButton(stringResource(R.string.locale_interface), scopeMode == "interface", { scopeMode = "interface" })
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton(stringResource(R.string.locale_selection), scopeMode == "selection", { scopeMode = "selection" })
            DialogChipButton(stringResource(R.string.locale_document), scopeMode == "document", { scopeMode = "document" })
        }

        OutlinedTextField(
            value = languageQuery,
            onValueChange = { languageQuery = it },
            label = { Text(stringResource(R.string.locale_find)) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        StationaryBorderedLazyList(
            height = 190.dp,
            emptyText = "—",
            isEmpty = filtered.isEmpty(),
        ) {
            items(filtered, key = { it }) { tag ->
                val isSelected = tag.equals(selectedTag, ignoreCase = true)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { selectedTag = tag }
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = languages.getValue(tag),
                        style = MaterialTheme.typography.bodyLarge.copy(
                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                            lineHeight = 24.sp,
                        ),
                        color = if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                    )
                    if (isSelected) {
                        Text(
                            text = "✓",
                            style = MaterialTheme.typography.labelMedium.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }

        if (scopeMode != "interface") Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = noProof, onCheckedChange = { noProof = it })
            DialogRowLabel(stringResource(R.string.locale_no_proof))
        }
    }
}

private data class ComplianceFindingUi(
    val paragraphId: Long,
    val start: Int,
    val end: Int,
    val ruleId: String,
    val ruleTitle: String,
    val message: String,
    val replacement: String?,
    val expectedText: String?,
    val occurrenceHash: Long,
    val fixActionJson: String?,
    val isNonTextFix: Boolean,
)

private data class CompliancePackUi(
    val id: String,
    val name: String,
    val language: String,
    val enabled: Boolean,
    val enabledByDefault: Boolean,
    val locked: Boolean,
    val ruleCount: Int,
)

private data class ComplianceConfigUi(
    val checkWriting: Boolean = true,
    val checkOrthography: Boolean = true,
    val checkTypography: Boolean = true,
    val checkLayout: Boolean = true,
    val checkStructure: Boolean = true,
    val enabledPacks: Set<String> = emptySet(),
    val disabledPacks: Set<String> = emptySet(),
    val packs: List<CompliancePackUi> = emptyList(),
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ComplianceCheckDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var activeTab by remember { mutableStateOf("overview") }
    var domain by remember { mutableStateOf("all") }
    var findings by remember { mutableStateOf<List<ComplianceFindingUi>>(emptyList()) }
    var configUi by remember { mutableStateOf(ComplianceConfigUi()) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    fun runAudit() {
        scope.launch {
            val payload = if (domain == "all") "{}" else JsonPayloadBuilder.obj("domain" to domain)
            dispatchCommand("proof.checkCompliance", payload).onSuccess { raw ->
                findings = parseComplianceFindings(raw)
                isError = false
                status = if (findings.isEmpty()) "No compliance findings." else "${findings.size} finding(s)."
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    fun loadConfig() {
        scope.launch {
            dispatchCommand("proof.getComplianceConfig", "{}").onSuccess { raw ->
                configUi = parseCompliancePacksAndConfig(raw)
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    fun saveConfig(next: ComplianceConfigUi) {
        scope.launch {
            val payload = JsonPayloadBuilder.obj(
                "checkWriting" to next.checkWriting,
                "checkOrthography" to next.checkOrthography,
                "checkTypography" to next.checkTypography,
                "checkLayout" to next.checkLayout,
                "checkStructure" to next.checkStructure,
                "enabledPacks" to next.enabledPacks.toList(),
                "disabledPacks" to next.disabledPacks.toList(),
            )
            dispatchCommand("proof.setComplianceConfig", payload).onSuccess {
                configUi = next
                isError = false
                status = "Compliance settings updated."
                loadConfig()
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    LaunchedEffect(domain, activeTab) {
        if (activeTab == "overview") runAudit() else loadConfig()
    }

    TabletDialogFrame(
        title = "Style & Compliance Check",
        subtitle = "Writing, orthography, typography, layout, and structure audit",
        onDismiss = onDismiss,
        confirmLabel = if (activeTab == "overview") "Re-scan" else "Refresh",
        dismissLabel = "Close",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = { if (activeTab == "overview") runAudit() else loadConfig() },
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DialogChipButton("Overview", activeTab == "overview", { activeTab = "overview" })
            DialogChipButton("Settings", activeTab == "settings", { activeTab = "settings" })
        }

        if (activeTab == "overview") {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                listOf(
                    "all" to "All",
                    "writing" to "Writing",
                    "orthography" to "Orthography",
                    "typography" to "Typography",
                    "layout" to "Layout",
                    "structure" to "Structure",
                ).forEach { (id, lbl) ->
                    DialogChipButton(lbl, domain == id, { domain = id })
                }
            }
            StationaryBorderedLazyList(
                height = 230.dp,
                emptyText = "Document passed all enabled compliance rules.",
                isEmpty = findings.isEmpty(),
            ) {
                items(findings, key = { "${it.paragraphId}:${it.start}:${it.ruleId}:${it.occurrenceHash}" }) { item ->
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = item.ruleTitle,
                            style = MaterialTheme.typography.labelLarge.copy(
                                fontWeight = FontWeight.SemiBold,
                                lineHeight = 20.sp,
                            ),
                        )
                        Text(
                            text = item.message,
                            style = MaterialTheme.typography.bodySmall.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (item.isNonTextFix && item.fixActionJson != null) {
                                OutlinedButton(
                                    onClick = {
                                        scope.launch {
                                            val fixPayload = JsonPayloadBuilder.obj(
                                                "paragraphId" to item.paragraphId,
                                                "start" to item.start,
                                                "end" to item.end,
                                                "fixAction" to JsonPayloadBuilder.rawJson(item.fixActionJson),
                                                "expectedText" to item.expectedText,
                                            )
                                            dispatchCommand("proof.applyComplianceFix", fixPayload).onSuccess {
                                                runAudit()
                                            }.onFailure { err ->
                                                isError = true
                                                status = err.message
                                            }
                                        }
                                    },
                                    modifier = Modifier.heightIn(min = 36.dp),
                                ) {
                                    Text("Apply Fix", fontSize = 13.sp, lineHeight = 20.sp)
                                }
                            } else if (!item.replacement.isNullOrEmpty() && item.expectedText != null) {
                                OutlinedButton(
                                    onClick = {
                                        scope.launch {
                                            val fixPayload = JsonPayloadBuilder.obj(
                                                "paragraphId" to item.paragraphId,
                                                "start" to item.start,
                                                "end" to item.end,
                                                "replacement" to item.replacement,
                                                "expectedText" to item.expectedText,
                                            )
                                            dispatchCommand("proof.applyComplianceFix", fixPayload).onSuccess {
                                                runAudit()
                                            }.onFailure { err ->
                                                isError = true
                                                status = err.message
                                            }
                                        }
                                    },
                                    modifier = Modifier.heightIn(min = 36.dp),
                                ) {
                                    Text("Fix -> ${item.replacement}", fontSize = 13.sp, lineHeight = 20.sp)
                                }
                            }
                            ActionTextButton("Ignore", onClick = {
                                scope.launch {
                                    val ignorePayload = JsonPayloadBuilder.obj(
                                        "paragraphId" to item.paragraphId,
                                        "ruleId" to item.ruleId,
                                        "occurrenceHash" to item.occurrenceHash,
                                    )
                                    dispatchCommand("proof.ignoreComplianceOccurrence", ignorePayload).onSuccess {
                                        runAudit()
                                    }
                                }
                            })
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                }
            }
        } else {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(
                        checked = configUi.checkWriting,
                        onCheckedChange = { saveConfig(configUi.copy(checkWriting = it)) },
                    )
                    DialogRowLabel("Writing")
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(
                        checked = configUi.checkOrthography,
                        onCheckedChange = { saveConfig(configUi.copy(checkOrthography = it)) },
                    )
                    DialogRowLabel("Orthography")
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(
                        checked = configUi.checkTypography,
                        onCheckedChange = { saveConfig(configUi.copy(checkTypography = it)) },
                    )
                    DialogRowLabel("Typography")
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(
                        checked = configUi.checkLayout,
                        onCheckedChange = { saveConfig(configUi.copy(checkLayout = it)) },
                    )
                    DialogRowLabel("Layout")
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(
                        checked = configUi.checkStructure,
                        onCheckedChange = { saveConfig(configUi.copy(checkStructure = it)) },
                    )
                    DialogRowLabel("Structure")
                }
            }
            StationaryBorderedLazyList(
                height = 200.dp,
                emptyText = "No compliance rule packs available.",
                isEmpty = configUi.packs.isEmpty(),
            ) {
                items(configUi.packs, key = { it.id }) { pack ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(
                            checked = pack.locked || pack.enabled,
                            enabled = !pack.locked,
                            onCheckedChange = { checked ->
                                if (!pack.locked) {
                                    val nextEnabled = configUi.enabledPacks.toMutableSet().apply { remove(pack.id) }
                                    val nextDisabled = configUi.disabledPacks.toMutableSet().apply { remove(pack.id) }
                                    if (checked != pack.enabledByDefault) {
                                        if (checked) nextEnabled.add(pack.id) else nextDisabled.add(pack.id)
                                    }
                                    saveConfig(
                                        configUi.copy(
                                            enabledPacks = nextEnabled,
                                            disabledPacks = nextDisabled,
                                        ),
                                    )
                                }
                            },
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            val title = pack.name.ifBlank { pack.id }
                            val badge = if (pack.locked) " [Locked]" else ""
                            Text(
                                text = "$title$badge",
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontWeight = FontWeight.Medium,
                                    lineHeight = 20.sp,
                                ),
                            )
                            Text(
                                text = "${pack.language} · ${pack.ruleCount} rules",
                                style = MaterialTheme.typography.bodySmall.copy(lineHeight = 16.sp),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                }
            }
        }
    }
}

@Composable
private fun CompareDocumentsDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var originalPath by remember(state.compareOriginalPath) { mutableStateOf(state.compareOriginalPath) }
    var revisedPath by remember(state.compareRevisedPath) { mutableStateOf(state.compareRevisedPath) }
    var author by remember { mutableStateOf("Reviewer") }
    var compareFormatting by remember { mutableStateOf(true) }
    var compareTables by remember { mutableStateOf(true) }
    var compareHeadersFooters by remember { mutableStateOf(true) }
    var compareNotes by remember { mutableStateOf(true) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Compare Documents",
        subtitle = "Generate tracked redline differences between two documents",
        onDismiss = onDismiss,
        confirmLabel = "Compare",
        confirmEnabled = originalPath.isNotBlank() && revisedPath.isNotBlank(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "originalPath" to originalPath.trim(),
                    "revisedPath" to revisedPath.trim(),
                    "author" to author.trim().ifEmpty { null },
                    "compareFormatting" to compareFormatting,
                    "compareTables" to compareTables,
                    "compareHeadersFooters" to compareHeadersFooters,
                    "compareNotes" to compareNotes,
                )
                dispatchCommand("compare.documents", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = originalPath,
                onValueChange = { originalPath = it },
                label = { Text("Original Document", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = callbacks.onPickCompareOriginalDocument,
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Browse...", fontSize = 13.sp, lineHeight = 20.sp)
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = revisedPath,
                onValueChange = { revisedPath = it },
                label = { Text("Revised Document", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = callbacks.onPickCompareRevisedDocument,
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Browse...", fontSize = 13.sp, lineHeight = 20.sp)
            }
        }
        OutlinedTextField(
            value = author,
            onValueChange = { author = it },
            label = { Text("Label changes with author", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = compareFormatting, onCheckedChange = { compareFormatting = it })
            DialogRowLabel("Compare formatting")
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = compareTables, onCheckedChange = { compareTables = it })
            DialogRowLabel("Compare tables")
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = compareHeadersFooters, onCheckedChange = { compareHeadersFooters = it })
            DialogRowLabel("Compare headers & footers")
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = compareNotes, onCheckedChange = { compareNotes = it })
            DialogRowLabel("Compare footnotes & endnotes")
        }
    }
}

private data class SubDocumentUi(
    val relId: String,
    val target: String,
    val locked: Boolean,
)

@Composable
private fun MasterDocumentWizardDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var subdocs by remember { mutableStateOf<List<SubDocumentUi>>(emptyList()) }
    var subdocPath by remember(state.masterSubdocPath) { mutableStateOf(state.masterSubdocPath) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    fun reload() {
        scope.launch {
            dispatchCommand("master.listSubDocuments", "{}").onSuccess { raw ->
                subdocs = parseSubDocuments(raw)
            }.onFailure { err ->
                isError = true
                status = err.message
            }
        }
    }

    LaunchedEffect(Unit) { reload() }

    TabletDialogFrame(
        title = "Master Document",
        subtitle = "Manage linked subdocuments, expand/collapse chapters, and sync templates",
        onDismiss = onDismiss,
        confirmLabel = "Expand All",
        dismissLabel = "Close",
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            ActionTextButton("Collapse All", onClick = {
                scope.launch {
                    dispatchCommand("master.collapseSubDocuments", """{"saveChanges":true}""").onSuccess {
                        isError = false
                        status = "Collapsed subdocuments."
                        reload()
                    }.onFailure { err ->
                        isError = true
                        status = err.message
                    }
                }
            })
        },
        onConfirm = {
            scope.launch {
                dispatchCommand("master.expandSubDocuments", """{"insertChapterSectionBreaks":true}""").onSuccess {
                    isError = false
                    status = "Expanded subdocuments."
                    reload()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = subdocPath,
                onValueChange = { subdocPath = it },
                label = { Text("Subdocument Path", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = callbacks.onPickMasterSubdocument,
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Browse...", fontSize = 13.sp, lineHeight = 20.sp)
            }
            OutlinedButton(
                enabled = subdocPath.isNotBlank(),
                onClick = {
                    scope.launch {
                        dispatchCommand(
                            "master.insertSubDocument",
                            JsonPayloadBuilder.obj("targetPath" to subdocPath.trim(), "atSelection" to true),
                        ).onSuccess {
                            isError = false
                            status = "Inserted subdocument."
                            reload()
                        }.onFailure { err ->
                            isError = true
                            status = err.message
                        }
                    }
                },
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Insert", fontSize = 13.sp, lineHeight = 20.sp)
            }
        }

        DialogSectionLabel("Linked Subdocuments")
        StationaryBorderedLazyList(
            height = 180.dp,
            emptyText = "No subdocuments linked in this document.",
            isEmpty = subdocs.isEmpty(),
        ) {
            items(subdocs, key = { it.relId }) { item ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = item.target,
                            style = MaterialTheme.typography.bodyMedium.copy(
                                fontWeight = FontWeight.Medium,
                                lineHeight = 22.sp,
                            ),
                        )
                        Text(
                            text = "${item.relId} • ${if (item.locked) "Locked" else "Unlocked"}",
                            style = MaterialTheme.typography.labelMedium.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    ActionTextButton(
                        label = if (item.locked) "Unlock" else "Lock",
                        onClick = {
                            scope.launch {
                                dispatchCommand(
                                    "master.setSubDocumentLock",
                                    JsonPayloadBuilder.obj("relId" to item.relId, "locked" to !item.locked),
                                ).onSuccess { reload() }
                            }
                        },
                    )
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RedactionAndPrivacyDialog(
    dispatchCommand: CommandDispatcher,
    callbacks: DialogHostCallbacks,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var redactQuery by remember { mutableStateOf("") }
    var replacementLabel by remember { mutableStateOf("[REDACTED]") }
    var stripCoreProps by remember { mutableStateOf(true) }
    val cleaned = stringResource(R.string.ux_cleaned)
    var stripComments by remember { mutableStateOf(false) }
    var stripRevisions by remember { mutableStateOf(false) }
    var stripImageMeta by remember { mutableStateOf(true) }
    var markCount by remember { mutableStateOf(0) }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    fun refreshMarks() {
        scope.launch {
            dispatchCommand("redact.listMarks", "{}").onSuccess { raw ->
                markCount = parseRedactMarkCount(raw)
            }
        }
    }

    LaunchedEffect(Unit) { refreshMarks() }

    var busy by remember { mutableStateOf(false) }
    var confirmation by remember { mutableStateOf<Pair<Boolean, JSONObject>?>(null) }
    fun applyPrivacy(copy: Boolean) {
        val payload = JsonPayloadBuilder.obj(
            "stripCoreProperties" to stripCoreProps, "stripComments" to stripComments,
            "acceptAndStripRevisions" to stripRevisions, "stripImageMetadata" to stripImageMeta,
            "stripAppProperties" to false, "stripCustomProperties" to false,
            "stripRsids" to false, "stripPrinterAndAuthorSettings" to false,
        )
        if (copy) {
            callbacks.onCleanCopy(payload)
            return
        }
        busy = true
        scope.launch {
            dispatchCommand("privacy.stripMetadata", payload).onSuccess {
                isError = false
                stripComments = false
                stripRevisions = false
                status = cleaned
            }.onFailure {
                isError = true
                status = it.message
            }
            busy = false
        }
    }
    fun request(copy: Boolean) {
        if (!stripComments && !stripRevisions) return applyPrivacy(copy)
        busy = true
        scope.launch {
            dispatchCommand("privacy.auditMetadata", "{}").mapCatching {
                val root = JSONObject(it)
                val data = root.optJSONObject("data") ?: root
                data.getInt("commentCount")
                data.getInt("revisionCount")
                confirmation = copy to data
            }.onFailure {
                isError = true
                status = it.message
            }
            busy = false
        }
    }
    confirmation?.let { (copy, data) ->
        val summary = listOfNotNull(
            if (stripComments) stringResource(R.string.ux_remove_comments) + " (" + data.getInt("commentCount") + ")" else null,
            if (stripRevisions) stringResource(R.string.ux_revisions) + " (" + data.getInt("revisionCount") + ")" else null,
        ).joinToString("\n")
        ConfirmReviewAction(stringResource(if (copy) R.string.ux_clean else R.string.ux_strip), summary,
            { confirmation = null }, { confirmation = null; applyPrivacy(copy) })
    }
    TabletDialogFrame(
        title = stringResource(R.string.ux_privacy),
        subtitle = stringResource(R.string.ux_redaction),
        onDismiss = onDismiss,
        confirmLabel = stringResource(R.string.ux_apply_marks) + " ($markCount)",
        confirmEnabled = markCount > 0 && !busy,
        dismissLabel = stringResource(R.string.ux_close),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                dispatchCommand(
                    "redact.applyToDocument",
                    JsonPayloadBuilder.obj("replacement" to replacementLabel.ifBlank { "[REDACTED]" }),
                ).onSuccess {
                    isError = false
                    status = null
                    refreshMarks()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel(stringResource(R.string.ux_privacy))
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(enabled = !busy, checked = stripCoreProps, onCheckedChange = { stripCoreProps = it })
                DialogRowLabel(stringResource(R.string.ux_author))
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(enabled = !busy, checked = stripComments, onCheckedChange = { stripComments = it })
            DialogRowLabel(stringResource(R.string.ux_remove_comments))
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(enabled = !busy, checked = stripRevisions, onCheckedChange = { stripRevisions = it })
            DialogRowLabel(stringResource(R.string.ux_revisions))
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(enabled = !busy, checked = stripImageMeta, onCheckedChange = { stripImageMeta = it })
                DialogRowLabel(stringResource(R.string.ux_image_meta))
            }
        }

        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val enabled = !busy && (stripCoreProps || stripComments || stripRevisions || stripImageMeta)
            ActionTextButton(stringResource(R.string.ux_clean), { request(true) }, enabled)
            ActionTextButton(stringResource(R.string.ux_strip), { request(false) }, enabled)
        }
        DialogSectionLabel(stringResource(R.string.ux_redaction))
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = redactQuery,
                onValueChange = { redactQuery = it },
            label = { Text(stringResource(R.string.ux_find), lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                enabled = redactQuery.isNotBlank(),
                onClick = {
                    scope.launch {
                        dispatchCommand(
                            "redact.findAndMark",
                            JsonPayloadBuilder.obj("query" to redactQuery),
                        ).onSuccess {
                            isError = false
                        status = null
                            refreshMarks()
                        }.onFailure { err ->
                            isError = true
                            status = err.message
                        }
                    }
                },
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text(stringResource(R.string.ux_mark_text), fontSize = 13.sp, lineHeight = 20.sp)
            }
        }

        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            OutlinedButton(
                onClick = {
                    scope.launch {
                        dispatchCommand("redact.addSelection", "{}").onSuccess {
                            isError = false
                        status = null
                            refreshMarks()
                        }.onFailure { err ->
                            isError = true
                            status = err.message
                        }
                    }
                },
                modifier = Modifier.heightIn(min = 42.dp),
            ) {
                Text(stringResource(R.string.ux_mark_selection), fontSize = 13.sp, lineHeight = 20.sp)
            }
            ActionTextButton(stringResource(R.string.ux_clear_marks), onClick = {
                scope.launch {
                    dispatchCommand("redact.clearMarks", "{}").onSuccess {
                        refreshMarks()
                        status = null
                    }
                }
            })
        }

        OutlinedTextField(
            value = replacementLabel,
            onValueChange = { replacementLabel = it },
            label = { Text(stringResource(R.string.ux_replace), lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ProtectDocumentDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var editMode by remember { mutableStateOf("readOnly") }
    var enforced by remember { mutableStateOf(true) }
    var password by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = stringResource(R.string.ux_restrict),
        subtitle = stringResource(R.string.ux_readable),
        onDismiss = onDismiss,
        confirmLabel = stringResource(if (editMode == "none" || !enforced) R.string.ux_none else R.string.locale_apply),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "edit" to editMode,
                    "enforced" to (editMode != "none" && enforced),
                    "password" to password.ifEmpty { null },
                )
                dispatchCommand("review.setDocumentProtection", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        DialogSectionLabel(stringResource(R.string.ux_restrict))
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            listOf(
            "none" to stringResource(R.string.ux_none),
            "readOnly" to stringResource(R.string.ux_readonly),
            "comments" to stringResource(R.string.ux_comments),
            "trackedChanges" to stringResource(R.string.ux_trackedchanges),
            "forms" to stringResource(R.string.ux_forms),
            ).forEach { (id, lbl) ->
                DialogChipButton(lbl, editMode == id, { editMode = id })
            }
        }
        DialogRowLabel(stringResource(when (if (enforced) editMode else "none") {
            "comments" -> R.string.ux_comments_desc
            "forms" -> R.string.ux_forms_desc
            "trackedChanges" -> R.string.ux_tracked_desc
            "readOnly" -> R.string.ux_readonly_desc
            else -> R.string.ux_restore_edits
        }))
        if (editMode != "none") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = enforced, onCheckedChange = { enforced = it })
                DialogRowLabel(stringResource(R.string.ux_restrict))
            }
            OutlinedTextField(
                value = password,
                onValueChange = { password = it },
                label = { Text("Password (optional)", lineHeight = 18.sp) },
                visualTransformation = PasswordVisualTransformation(),
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

@Composable
private fun SaveNamedVersionDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var label by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Save Named Version",
        subtitle = "Create a checkpoint in the document's version history",
        onDismiss = onDismiss,
        confirmLabel = "Save Version",
        confirmEnabled = label.trim().isNotEmpty(),
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                dispatchCommand(
                    "version.saveNamed",
                    JsonPayloadBuilder.obj("label" to label.trim()),
                ).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = label,
            onValueChange = { label = it },
            label = { Text("Version Label (e.g. Draft for Legal Review)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun LossWarningDialog(
    formatId: String,
    targetDisplayName: String?,
    callbacks: DialogHostCallbacks,
    onDismiss: () -> Unit,
) {
    val upper = formatId.uppercase()
    TabletDialogFrame(
        title = "Formatting Compatibility Warning",
        subtitle = targetDisplayName?.let { "Saving \"$it\" as $upper" } ?: "Saving as $upper",
        onDismiss = onDismiss,
        confirmLabel = "Continue as $upper",
        dismissLabel = "Cancel",
        extraFooterActions = {
            ActionTextButton(
                label = "Save as DOCX (Lossless)",
                onClick = {
                    callbacks.onExportLosslessFormat("docx")
                    onDismiss()
                },
            )
        },
        onConfirm = {
            callbacks.onConfirmLossyFormatSave(formatId)
            onDismiss()
        },
    ) {
        Text(
            text = "Saving in $upper format may omit advanced Word layout features such as tracked revisions, custom styles, comments, or complex drawing anchors.",
            style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 22.sp),
        )
        Text(
            text = "Choose \"Save as DOCX (Lossless)\" to preserve full document fidelity.",
            style = MaterialTheme.typography.bodySmall.copy(lineHeight = 20.sp),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun DocumentPropertiesDialog(
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf("") }
    var subject by remember { mutableStateOf("") }
    var author by remember { mutableStateOf("") }
    var keywords by remember { mutableStateOf("") }
    var category by remember { mutableStateOf("") }
    var description by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    LaunchedEffect(Unit) {
        dispatchCommand("doc.getProperties", "{}").onSuccess { raw ->
            runCatching {
                val root = JSONObject(raw)
                val data = root.optJSONObject("data") ?: root
                val core = data.optJSONObject("core") ?: data
                title = core.optString("title", "")
                subject = core.optString("subject", "")
                author = core.optString("creator", core.optString("author", ""))
                keywords = core.optString("keywords", "")
                category = core.optString("category", "")
                description = core.optString("description", "")
            }
        }
    }

    TabletDialogFrame(
        title = "Document Properties",
        subtitle = "Edit OOXML core metadata properties",
        onDismiss = onDismiss,
        confirmLabel = "Save Properties",
        statusMessage = status,
        isErrorStatus = isError,
        onConfirm = {
            scope.launch {
                val payload = JsonPayloadBuilder.obj(
                    "title" to title,
                    "subject" to subject,
                    "creator" to author,
                    "keywords" to keywords,
                    "category" to category,
                    "description" to description,
                )
                dispatchCommand("doc.setProperties", payload).onSuccess {
                    onDismiss()
                }.onFailure { err ->
                    isError = true
                    status = err.message
                }
            }
        },
    ) {
        OutlinedTextField(
            value = title,
            onValueChange = { title = it },
            label = { Text("Title", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = author,
                onValueChange = { author = it },
                label = { Text("Author", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = subject,
                onValueChange = { subject = it },
                label = { Text("Subject", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = keywords,
                onValueChange = { keywords = it },
                label = { Text("Keywords", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = category,
                onValueChange = { category = it },
                label = { Text("Category", lineHeight = 18.sp) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
        }
        OutlinedTextField(
            value = description,
            onValueChange = { description = it },
            label = { Text("Comments / Description", lineHeight = 18.sp) },
            minLines = 2,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun SettingsDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    dispatchCommand: CommandDispatcher,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var darkUi by remember(state.darkUi) { mutableStateOf(state.darkUi) }
    var darkCanvas by remember(state.darkCanvas) { mutableStateOf(state.darkCanvas) }
    var spreadMode by remember(state.spreadMode) { mutableStateOf(state.spreadMode) }
    var defaultTabPt by remember { mutableStateOf("36") }
    var status by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }

    TabletDialogFrame(
        title = "Settings",
        subtitle = "Display preferences, defaults, and licensing",
        onDismiss = onDismiss,
        confirmLabel = "Apply",
        statusMessage = status,
        isErrorStatus = isError,
        extraFooterActions = {
            OutlinedButton(
                onClick = callbacks.onPickLicenseFile,
                modifier = Modifier.heightIn(min = 42.dp),
            ) {
                Text("Install License...", fontSize = 13.sp, lineHeight = 20.sp)
            }
        },
        onConfirm = {
            callbacks.onToggleDarkUi(darkUi)
            callbacks.onToggleDarkCanvas(darkCanvas)
            callbacks.onToggleSpreadMode(spreadMode)
            val tabPt = defaultTabPt.toDoubleOrNull()
            if (tabPt != null && tabPt > 0.0) {
                scope.launch {
                    dispatchCommand(
                        "doc.setDefaultTabStop",
                        JsonPayloadBuilder.obj("pt" to tabPt),
                    ).onSuccess {
                        onDismiss()
                    }.onFailure { err ->
                        isError = true
                        status = err.message
                    }
                }
            } else {
                onDismiss()
            }
        },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            DialogRowLabel("Dark UI Theme")
            Switch(checked = darkUi, onCheckedChange = { darkUi = it })
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            DialogRowLabel("Dark Canvas Mode")
            Switch(checked = darkCanvas, onCheckedChange = { darkCanvas = it })
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            DialogRowLabel("Two-Page Spread Layout")
            Switch(checked = spreadMode, onCheckedChange = { spreadMode = it })
        }
        OutlinedTextField(
            value = defaultTabPt,
            onValueChange = { defaultTabPt = it },
            label = { Text("Default Tab Stop (pt)", lineHeight = 18.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        if (state.supportedImportExtensions.isNotEmpty()) {
            DialogSectionLabel("Supported Import Extensions")
            Text(
                text = state.supportedImportExtensions.joinToString(", ") { ".$it" },
                style = MaterialTheme.typography.bodySmall.copy(lineHeight = 20.sp),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun AboutDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    aboutInfoLines: List<String> = emptyList(),
    aboutLicensePrompt: AndroidEditionLicensePrompt? = null,
    onDismiss: () -> Unit,
) {
    val edition = state.editionInfo
    val subtitleSuffix = when {
        edition.isCommunity -> "Community Edition"
        BuildConfig.IS_AIRGAPPED -> "Pro Air-Gapped Enterprise"
        else -> "Pro Enterprise Edition"
    }
    TabletDialogFrame(
        title = "About ${edition.displayName}",
        subtitle = "Version ${BuildConfig.VERSION_NAME} • $subtitleSuffix",
        onDismiss = onDismiss,
        confirmLabel = null,
        dismissLabel = "Close",
        extraFooterActions = if (aboutLicensePrompt != null) {
            {
                OutlinedButton(
                    onClick = callbacks.onPickLicenseFile,
                    modifier = Modifier.heightIn(min = 42.dp),
                ) {
                    AscenderSafeText(
                        text = aboutLicensePrompt.buttonLabel,
                        fontSize = 13.sp,
                    )
                }
            }
        } else {
            null
        },
    ) {
        Text(
            text = "High-performance word processor for Android tablets powered by the Rocx layout, OOXML, and typography engine.",
            style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 22.sp),
        )
        if (aboutInfoLines.isNotEmpty()) {
            DialogSectionLabel("Edition & License Status")
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            ) {
                Column(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    aboutInfoLines.forEach { line ->
                        AscenderSafeText(
                            text = line,
                            fontSize = 13.sp,
                        )
                    }
                }
            }
        }
        if (aboutLicensePrompt != null) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.55f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    AscenderSafeText(
                        text = aboutLicensePrompt.statusHint
                            ?: aboutLicensePrompt.fileDialogTitle,
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onTertiaryContainer,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(modifier = Modifier.width(10.dp))
                    OutlinedButton(
                        onClick = callbacks.onPickLicenseFile,
                        modifier = Modifier.heightIn(min = 40.dp),
                    ) {
                        AscenderSafeText(
                            text = aboutLicensePrompt.buttonLabel,
                            fontSize = 13.sp,
                        )
                    }
                }
            }
        }
        DialogSectionLabel("Active Capabilities")
        StationaryBorderedLazyList(
            height = 180.dp,
            emptyText = "Core Community editing and export capabilities enabled.",
            isEmpty = edition.capabilities.isEmpty(),
        ) {
            items(edition.capabilities, key = { it }) { cap ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                ) {
                    DialogRowLabel(cap)
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
    }
}

@Composable
private fun RecoveryPromptDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    onDismiss: () -> Unit,
) {
    var selected by remember(state.recoverableDrafts, state.recoveryError) { mutableStateOf<String?>(null) }
    state.recoverableDrafts.singleOrNull { it.documentId == selected }?.let { draft ->
        ConfirmReviewAction(
            stringResource(R.string.ux_discard),
            (draft.displayName ?: draft.documentId) + "\n" + AutoRecoverCoordinator.formatSavedTimestamp(draft.savedAtEpochSecs),
            { selected = null },
            {
                selected = null
                callbacks.onDiscardRecoveryDraft(draft)
            },
        )
    }
    TabletDialogFrame(
        title = stringResource(R.string.ux_recovery),
        subtitle = stringResource(R.string.ux_recovery_hint),
        onDismiss = onDismiss,
        confirmLabel = null,
        dismissLabel = stringResource(R.string.ux_keep),
        statusMessage = state.recoveryError,
        isErrorStatus = state.recoveryError != null,
        extraFooterActions = {
            if (state.recoveryError != null) ActionTextButton(stringResource(R.string.ux_retry), callbacks.onRefreshDrafts)
        },
    ) {
        StationaryBorderedLazyList(
            height = 240.dp,
            emptyText = state.recoveryError ?: stringResource(R.string.ux_no_drafts),
            isEmpty = state.recoverableDrafts.isEmpty(),
        ) {
            items(state.recoverableDrafts, key = { it.documentId }) { draft ->
                val title = draft.displayName?.takeIf { it.isNotBlank() } ?: draft.documentId
                val savedAt = AutoRecoverCoordinator.formatSavedTimestamp(draft.savedAtEpochSecs)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = title,
                            style = MaterialTheme.typography.bodyLarge.copy(
                                fontWeight = FontWeight.Medium,
                                lineHeight = 24.sp,
                            ),
                        )
                        Text(
                            text = "Rev ${draft.revision} • Gen ${draft.generation} • $savedAt",
                            style = MaterialTheme.typography.labelMedium.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        ActionTextButton(
                        label = stringResource(R.string.ux_discard),
                        enabled = state.recoveryError == null,
                        onClick = { selected = draft.documentId },
                        )
                        OutlinedButton(
                        enabled = state.recoveryError == null,
                        onClick = {
                                callbacks.onRestoreRecoveryDraft(draft.documentId)
                                onDismiss()
                            },
                            modifier = Modifier.heightIn(min = 38.dp),
                        ) {
                        Text(stringResource(R.string.ux_restore), fontSize = 13.sp, lineHeight = 20.sp)
                        }
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            }
        }
    }
}

@Composable
private fun UnsavedChangesPromptDialog(
    state: DialogHostState,
    callbacks: DialogHostCallbacks,
    onDismiss: () -> Unit,
) {
    val name = state.documentSummary?.displayName?.takeIf { it.isNotBlank() } ?: "Untitled"
    TabletDialogFrame(
        title = "Unsaved Changes",
        subtitle = "Save changes to \"$name\" before closing?",
        onDismiss = onDismiss,
        confirmLabel = "Save",
        dismissLabel = "Cancel",
        extraFooterActions = {
            ActionTextButton(
                label = "Don't Save",
                onClick = {
                    callbacks.onDiscardAndClose()
                    onDismiss()
                },
            )
        },
        onConfirm = {
            callbacks.onSaveAndClose()
            onDismiss()
        },
    ) {
        Text(
            text = "Your recent edits have not been saved to storage yet. Closing without saving will discard uncommitted changes.",
            style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 22.sp),
        )
    }
}

@Composable
private fun StatRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DialogRowLabel(label)
        Text(
            text = value,
            style = MaterialTheme.typography.bodyLarge.copy(
                fontWeight = FontWeight.SemiBold,
                lineHeight = 24.sp,
            ),
        )
    }
}

private fun parseFindStatus(
    raw: String,
    isReplace: Boolean = false,
    isReplaceAll: Boolean = false,
): String = runCatching {
    val root = JSONObject(raw)
    val data = root.optJSONObject("data") ?: root
    when {
        isReplaceAll -> {
            val count = data.optInt("replacedCount", data.optInt("count", 0))
            "Replaced $count occurrence(s)."
        }
        isReplace -> {
            val replaced = data.optBoolean("replaced", true)
            if (replaced) "Replaced match." else "No match to replace."
        }
        else -> {
            val found = data.optBoolean("found", data.optBoolean("matched", false))
            if (found) "Match selected." else "No matches found."
        }
    }
}.getOrDefault("Search completed.")

private fun parseWordCountMetrics(raw: String): WordCountMetrics = runCatching {
    val root = JSONObject(raw)
    val d = root.optJSONObject("data") ?: root
    WordCountMetrics(
        pages = d.optInt("pages", d.optInt("pageCount", 0)),
        words = d.optInt("words", d.optInt("wordCount", 0)),
        charsNoSpaces = d.optInt(
            "charsNoSpaces",
            d.optInt("charactersNoSpaces", d.optInt("charsWithoutSpaces", 0)),
        ),
        charsWithSpaces = d.optInt("charactersWithSpaces", d.optInt("charsWithSpaces", 0)),
        paragraphs = d.optInt("paragraphs", d.optInt("paragraphCount", 0)),
        lines = d.optInt("lines", d.optInt("lineCount", 0)),
    )
}.getOrDefault(WordCountMetrics())

private fun parseProofSpans(raw: String): List<ProofSpanUi> = runCatching {
    val root = JSONObject(raw)
    val data = root.optJSONObject("data") ?: root
    val arr = data.optJSONArray("spans") ?: return emptyList()
    buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val pid = o.optLong("paragraphId", -1L)
            val start = o.optInt("utf16Start", o.optInt("start", 0))
            val end = o.optInt("utf16End", o.optInt("end", start))
            val word = o.optString("text", o.optString("word", ""))
            if (pid < 0L || word.isEmpty()) continue
            val sugArr = o.optJSONArray("suggestions")
            val suggestions = buildList {
                if (sugArr != null) {
                    for (j in 0 until sugArr.length()) {
                        val s = sugArr.optString(j, "")
                        if (s.isNotEmpty()) add(s)
                    }
                }
            }
            add(ProofSpanUi(pid, start, end, word, suggestions))
        }
    }
}.getOrDefault(emptyList())

private fun parseComplianceFindings(raw: String): List<ComplianceFindingUi> = runCatching {
    val root = JSONObject(raw)
    val data = root.optJSONObject("data") ?: root
    val arr = data.optJSONArray("findings") ?: data.optJSONArray("issues") ?: return emptyList()
    buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val pid = o.optLong("paragraphId", -1L)
            if (pid < 0L) continue
            val ruleId = o.optString("ruleId", "rule")
            val fixObj = o.optJSONObject("fixAction")
            val fixKind = fixObj?.optString("kind", "").orEmpty()
            val firstSuggestion = o.optJSONArray("suggestions")?.optString(0)?.ifEmpty { null }
            add(
                ComplianceFindingUi(
                    paragraphId = pid,
                    start = o.optInt("utf16Start", o.optInt("start", 0)),
                    end = o.optInt("utf16End", o.optInt("end", 0)),
                    ruleId = ruleId,
                    ruleTitle = o.optString("ruleTitle", ruleId).ifBlank { ruleId },
                    message = o.optString("message", ""),
                    replacement = firstSuggestion ?: o.optString("replacement", "").ifEmpty { null },
                    expectedText = o.optString("currentText", o.optString("expectedText", "")).ifEmpty { null },
                    occurrenceHash = o.optLong("occurrenceHash", 0L),
                    fixActionJson = fixObj?.toString(),
                    isNonTextFix = fixObj != null && fixKind != "replaceText",
                ),
            )
        }
    }
}.getOrDefault(emptyList())

private fun parseCompliancePacksAndConfig(raw: String): ComplianceConfigUi = runCatching {
    val root = JSONObject(raw)
    val data = root.optJSONObject("data") ?: root
    val cfg = data.optJSONObject("config") ?: JSONObject()
    fun readSet(key: String): Set<String> {
        val arr = cfg.optJSONArray(key) ?: return emptySet()
        return buildSet {
            for (i in 0 until arr.length()) {
                val s = arr.optString(i, "").trim()
                if (s.isNotEmpty()) add(s)
            }
        }
    }
    val packsArr = data.optJSONArray("packs")
    val packs = buildList {
        if (packsArr != null) {
            for (i in 0 until packsArr.length()) {
                val p = packsArr.optJSONObject(i) ?: continue
                val id = p.optString("id", "")
                if (id.isBlank()) continue
                add(
                    CompliancePackUi(
                        id = id,
                        name = p.optString("name", id),
                        language = p.optString("language", "*"),
                        enabled = p.optBoolean("enabled", p.optBoolean("enabledByDefault", true)),
                        enabledByDefault = p.optBoolean("enabledByDefault", true),
                        locked = p.optBoolean("locked", false),
                        ruleCount = p.optInt("ruleCount", 0),
                    ),
                )
            }
        }
    }
    ComplianceConfigUi(
        checkWriting = cfg.optBoolean("checkWriting", true),
        checkOrthography = cfg.optBoolean("checkOrthography", true),
        checkTypography = cfg.optBoolean("checkTypography", true),
        checkLayout = cfg.optBoolean("checkLayout", true),
        checkStructure = cfg.optBoolean("checkStructure", true),
        enabledPacks = readSet("enabledPacks"),
        disabledPacks = readSet("disabledPacks"),
        packs = packs,
    )
}.getOrDefault(ComplianceConfigUi())

private fun parseSubDocuments(raw: String): List<SubDocumentUi> = runCatching {
    val root = JSONObject(raw)
    val data = root.optJSONObject("data") ?: root
    val arr = data.optJSONArray("subDocuments") ?: data.optJSONArray("items") ?: return emptyList()
    buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val relId = o.optString("relId", "")
            if (relId.isBlank()) continue
            add(
                SubDocumentUi(
                    relId = relId,
                    target = o.optString("target", o.optString("targetPath", relId)),
                    locked = o.optBoolean("locked", false),
                ),
            )
        }
    }
}.getOrDefault(emptyList())

private fun parseRedactMarkCount(raw: String): Int = runCatching {
    val root = JSONObject(raw)
    val data = root.optJSONObject("data") ?: root
    data.optJSONArray("marks")?.length() ?: 0
}.getOrDefault(0)

@Composable
private fun ConfirmReviewAction(label: String, summary: String, cancel: () -> Unit, confirm: () -> Unit) {
    val safe = remember { androidx.compose.ui.focus.FocusRequester() }
    androidx.compose.material3.AlertDialog(
        onDismissRequest = cancel,
        title = { Text(label) },
        text = { Text(summary) },
        dismissButton = {
            OutlinedButton(onClick = cancel, modifier = Modifier.focusRequester(safe)) {
                Text(stringResource(R.string.locale_cancel))
            }
            LaunchedEffect(Unit) { safe.requestFocus() }
        },
        confirmButton = { ActionTextButton(label, confirm) },
    )
}
