package dev.rocx.dialogs

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import uniffi.rocx_android.AndroidDocumentSummary
import uniffi.rocx_android.AndroidEditionInfo
import uniffi.rocx_android.AndroidProofPackSpec
import uniffi.rocx_android.AndroidRecoverableDraft

/**
 * Full desktop-parity tablet modal dialog catalog.
 */
sealed interface ActiveTabletDialog {
    // Formatting
    data object Font : ActiveTabletDialog
    data object Paragraph : ActiveTabletDialog
    data object Tabs : ActiveTabletDialog
    data object BordersAndShading : ActiveTabletDialog
    data object PageSetup : ActiveTabletDialog
    data object PageBorders : ActiveTabletDialog
    data object StylesManager : ActiveTabletDialog
    data class NewOrModifyStyle(val modifyStyleId: String? = null) : ActiveTabletDialog
    data object TableStyle : ActiveTabletDialog
    data object MultilevelList : ActiveTabletDialog
    data object DropCap : ActiveTabletDialog
    data object LineNumbers : ActiveTabletDialog

    // Objects & Tables
    data object InsertTable : ActiveTabletDialog
    data object TableProperties : ActiveTabletDialog
    data object TableFormula : ActiveTabletDialog
    data object TableSort : ActiveTabletDialog
    data object SplitCell : ActiveTabletDialog
    data class ConvertTextTable(val tableToText: Boolean = false) : ActiveTabletDialog
    data object ImageProperties : ActiveTabletDialog
    data object ImageCrop : ActiveTabletDialog
    data object ImageResize : ActiveTabletDialog
    data object Hyperlink : ActiveTabletDialog
    data object Bookmark : ActiveTabletDialog
    data object Equation : ActiveTabletDialog
    data object InsertSymbol : ActiveTabletDialog
    data object Watermark : ActiveTabletDialog

    // Tools, Review & App
    data class FindReplace(val replaceMode: Boolean = false) : ActiveTabletDialog
    data object GoTo : ActiveTabletDialog
    data object WordCount : ActiveTabletDialog
    data object SpellingAndProofing : ActiveTabletDialog
    data object LanguageAndLocale : ActiveTabletDialog
    data object ComplianceCheck : ActiveTabletDialog
    data object CompareDocuments : ActiveTabletDialog
    data object MasterDocumentWizard : ActiveTabletDialog
    data object RedactionAndPrivacy : ActiveTabletDialog
    data object ProtectDocument : ActiveTabletDialog
    data object SaveNamedVersion : ActiveTabletDialog
    data class LossWarning(
        val formatId: String,
        val targetDisplayName: String? = null,
    ) : ActiveTabletDialog
    data object DocumentProperties : ActiveTabletDialog
    data object Settings : ActiveTabletDialog
    data object About : ActiveTabletDialog
    data object RecoveryPrompt : ActiveTabletDialog
    data object UnsavedChangesPrompt : ActiveTabletDialog
    data object ZoteroCitation : ActiveTabletDialog
    data object ZoteroPrefs : ActiveTabletDialog
    data object ZoteroUnlinkConfirm : ActiveTabletDialog
    data object ZoteroSettings : ActiveTabletDialog
}

/**
 * Maps desktop `SLOT_REGISTRY` dialog slot identifiers to [ActiveTabletDialog] targets.
 */
object DialogSlotRouter {
    private val slotToDialog: Map<String, ActiveTabletDialog> = mapOf(
        // Formatting
        "font.dialog" to ActiveTabletDialog.Font,
        "format.font" to ActiveTabletDialog.Font,
        "paragraph.dialog" to ActiveTabletDialog.Paragraph,
        "format.paragraph" to ActiveTabletDialog.Paragraph,
        "format.tabs" to ActiveTabletDialog.Tabs,
        "format.bordersAndShading" to ActiveTabletDialog.BordersAndShading,
        "layout.pageSetup" to ActiveTabletDialog.PageSetup,
        "design.pageBorders" to ActiveTabletDialog.PageBorders,
        "styles.manage" to ActiveTabletDialog.StylesManager,
        "styles.inspector" to ActiveTabletDialog.StylesManager,
        "styles.new" to ActiveTabletDialog.NewOrModifyStyle(modifyStyleId = null),
        "styles.modify" to ActiveTabletDialog.NewOrModifyStyle(modifyStyleId = "Normal"),
        "table.editTableStyle" to ActiveTabletDialog.TableStyle,
        "paragraph.multilevelList" to ActiveTabletDialog.MultilevelList,
        "insert.dropCap" to ActiveTabletDialog.DropCap,
        "layout.lineNumbers" to ActiveTabletDialog.LineNumbers,

        // Objects & Tables
        "insert.table" to ActiveTabletDialog.InsertTable,
        "table.properties" to ActiveTabletDialog.TableProperties,
        "table.formula" to ActiveTabletDialog.TableFormula,
        "table.sort" to ActiveTabletDialog.TableSort,
        "table.splitCell" to ActiveTabletDialog.SplitCell,
        "table.convertTextToTable" to ActiveTabletDialog.ConvertTextTable(tableToText = false),
        "table.convertTableToText" to ActiveTabletDialog.ConvertTextTable(tableToText = true),
        "insert.image" to ActiveTabletDialog.ImageProperties,
        "image.properties" to ActiveTabletDialog.ImageProperties,
        "image.crop" to ActiveTabletDialog.ImageCrop,
        "image.resize" to ActiveTabletDialog.ImageResize,
        "shape.resize" to ActiveTabletDialog.ImageResize,
        "insert.hyperlink" to ActiveTabletDialog.Hyperlink,
        "insert.bookmark" to ActiveTabletDialog.Bookmark,
        "insert.equation" to ActiveTabletDialog.Equation,
        "equation.edit" to ActiveTabletDialog.Equation,
        "insert.symbol" to ActiveTabletDialog.InsertSymbol,
        "insert.watermark" to ActiveTabletDialog.Watermark,

        // Tools, Review & App
        "edit.find" to ActiveTabletDialog.FindReplace(replaceMode = false),
        "edit.replace" to ActiveTabletDialog.FindReplace(replaceMode = true),
        "edit.goTo" to ActiveTabletDialog.GoTo,
        "tools.wordCount" to ActiveTabletDialog.WordCount,
        "tools.spelling" to ActiveTabletDialog.SpellingAndProofing,
        "tools.thesaurus" to ActiveTabletDialog.SpellingAndProofing,
        "tools.dictionaries" to ActiveTabletDialog.SpellingAndProofing,
        "tools.language" to ActiveTabletDialog.LanguageAndLocale,
        "tools.compliance" to ActiveTabletDialog.ComplianceCheck,
        "compare.documents" to ActiveTabletDialog.CompareDocuments,
        "review.merge" to ActiveTabletDialog.CompareDocuments,
        "master.manage" to ActiveTabletDialog.MasterDocumentWizard,
        "master.convertToMaster" to ActiveTabletDialog.MasterDocumentWizard,
        "master.insertSubDocument" to ActiveTabletDialog.MasterDocumentWizard,
        "master.applyTemplateToAll" to ActiveTabletDialog.MasterDocumentWizard,
        "review.redact" to ActiveTabletDialog.RedactionAndPrivacy,
        "review.inspectPrivacy" to ActiveTabletDialog.RedactionAndPrivacy,
        "review.protectDocument" to ActiveTabletDialog.ProtectDocument,
        "version.save_named" to ActiveTabletDialog.SaveNamedVersion,
        "file.properties" to ActiveTabletDialog.DocumentProperties,
        "app.settings" to ActiveTabletDialog.Settings,
        "help.about" to ActiveTabletDialog.About,
        "zotero.addEditCitation" to ActiveTabletDialog.ZoteroCitation,
        "zotero.documentPrefs" to ActiveTabletDialog.ZoteroPrefs,
        "zotero.unlinkCitations" to ActiveTabletDialog.ZoteroUnlinkConfirm,
        "zotero.togglePane" to ActiveTabletDialog.ZoteroSettings,
    )

    fun dialogForSlotId(slotId: String): ActiveTabletDialog? = slotToDialog[slotId.trim()]

    fun supportedSlotIds(): Set<String> = slotToDialog.keys
}

/**
 * Runtime and host context snapshot consumed by tablet dialogs.
 */
data class DialogHostState(
    val editionInfo: AndroidEditionInfo = AndroidEditionInfo(
        id = "community",
        displayName = "Rocx",
        capabilities = emptyList(),
        isCommunity = true,
    ),
    val documentSummary: AndroidDocumentSummary? = null,
    val availableFonts: List<String> = listOf(
        "Calibri",
        "Cambria",
        "Times New Roman",
        "Arial",
        "Courier New",
        "Carlito",
        "Caladea",
        "Liberation Sans",
        "Liberation Serif",
        "Liberation Mono",
    ),
    val supportedLocales: List<String> = listOf(
        "en-US",
        "de-DE",
        "fr-FR",
        "es-ES",
        "ar-EG",
        "he-IL",
        "ja-JP",
        "ko-KR",
        "zh-CN",
        "hi",
        "id",
        "pl",
        "pt-BR",
        "ru",
        "tr",
        "bg",
        "hr",
        "cs",
        "da",
        "nl",
        "et",
        "fi",
        "el",
        "hu",
        "ga",
        "it",
        "lv",
        "lt",
        "mt",
        "pt-PT",
        "ro",
        "sk",
        "sl",
        "sv",
    ),
    val supportedImportExtensions: List<String> = emptyList(),
    val proofingPacks: List<AndroidProofPackSpec> = emptyList(),
    val recoverableDrafts: List<AndroidRecoverableDraft> = emptyList(),
    val recoveryError: String? = null,
    val darkUi: Boolean = false,
    val darkCanvas: Boolean = false,
    val spreadMode: Boolean = false,
    val activeLocaleTag: String = "en-US",
    val selectedDrawingId: Long? = null,
    val activeSelectionText: String = "",
    val compareOriginalPath: String = "",
    val compareRevisedPath: String = "",
    val masterSubdocPath: String = "",
    val wordCountMethodId: String = WordCountMethodOption.UAX29.id,
)

/**
 * Supported token-based word counting methods matching the core Rocx engine.
 */
enum class WordCountMethodOption(
    val id: String,
    val label: String,
    val description: String,
) {
    UAX29(
        id = "uax29",
        label = "Unicode (UAX #29)",
        description = "Unicode Standard Annex #29 word boundaries (Rocx default). Keeps contractions (don't) and formatted numbers (3.14) together, splits hyphenated words (well-known = 2) and slashes (and/or = 2), ignores standalone punctuation, and counts Han/Hiragana characters individually.",
    ),
    MICROSOFT_WORD(
        id = "microsoftWord",
        label = "Microsoft Word\u2013compatible",
        description = "Matches Microsoft Word. Counts hyphenated words (well-known = 1), contractions, URLs, and unspaced slashes (and/or = 1) as single words, splits on en/em dashes (a\u2014b = 2), counts standalone spaced symbols (salt & pepper = 3), and counts each Chinese/Japanese character as one word.",
    ),
    LIBREOFFICE_WRITER(
        id = "libreOfficeWriter",
        label = "LibreOffice Writer (Hyphen-Joined)",
        description = "Matches LibreOffice Writer (and Google Docs for Latin prose). Keeps hyphenated words together (well-known = 1), splits on slashes (and/or = 2) and dashes (a\u2014b = 2), excludes standalone punctuation and symbols (salt & pepper = 2), and counts each Chinese/Japanese character as one word.",
    ),
    WHITESPACE(
        id = "whitespace",
        label = "Whitespace-Delimited (wc -w)",
        description = "Splits text strictly on whitespace, matching Unix wc -w. Every space-separated token counts as one word, including hyphenated words, slashes, unspaced dashes, URLs, standalone symbols, and unspaced East Asian text.",
    ),
    ALPHABETIC_ONLY(
        id = "alphabeticOnly",
        label = "Letters Only (Exclude Numbers)",
        description = "Counts only Unicode words containing at least one letter. Excludes standalone numbers (2026, $1,500.00) and punctuation, useful for prose-only academic, journalism, and translation limits.",
    ),
    ;

    companion object {
        fun fromId(raw: String?): WordCountMethodOption =
            entries.firstOrNull { it.id == raw?.trim() } ?: UAX29
    }
}

/**
 * Host OS and session callbacks invoked by dialogs for SAF pickers, Photo Picker, locale sync,
 * background WorkManager downloads, and recovery lifecycle.
 */
data class DialogHostCallbacks(
    val onLaunchPhotoPicker: () -> Unit = {},
    val onPickCompareOriginalDocument: () -> Unit = {},
    val onPickCompareRevisedDocument: () -> Unit = {},
    val onPickMasterSubdocument: () -> Unit = {},
    val onPickLicenseFile: () -> Unit = {},
    val onLocaleSelected: (bcp47Tag: String) -> Unit = {},
    val onRequestPackDownload: (AndroidProofPackSpec) -> Unit = {},
    val onToggleDarkUi: (Boolean) -> Unit = {},
    val onToggleDarkCanvas: (Boolean) -> Unit = {},
    val onToggleSpreadMode: (Boolean) -> Unit = {},
    val onRestoreRecoveryDraft: (documentId: String) -> Unit = {},
    val onDiscardRecoveryDraft: (draft: AndroidRecoverableDraft) -> Unit = {},
    val onRefreshDrafts: () -> Unit = {},
    val onCleanCopy: (String) -> Unit = {},
    val onSaveAndClose: () -> Unit = {},
    val onDiscardAndClose: () -> Unit = {},
    val onConfirmLossyFormatSave: (formatId: String) -> Unit = {},
    val onExportLosslessFormat: (formatId: String) -> Unit = {},
    val onSaveWordCountMethod: (methodId: String) -> Unit = {},
)

/**
 * Dispatches one canonical command to the active document handle and reports success/error JSON.
 */
typealias CommandDispatcher = suspend (commandId: String, paramsJson: String) -> Result<String>

/**
 * Pure Kotlin JSON string builder helper avoiding runtime `org.json` dependency in JVM unit tests
 * while producing clean RFC 8259 JSON payloads for `doc.executeCommand`.
 */
internal object JsonPayloadBuilder {
    fun escapeString(value: String): String = buildString(value.length + 8) {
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
                else -> if (ch.code < 0x20) {
                    append("\\u")
                    append(ch.code.toString(16).padStart(4, '0'))
                } else {
                    append(ch)
                }
            }
        }
        append('"')
    }

    fun obj(vararg pairs: Pair<String, Any?>): String = buildString {
        append('{')
        var first = true
        for ((k, v) in pairs) {
            if (v == null) continue
            if (!first) append(',')
            first = false
            append(escapeString(k))
            append(':')
            appendValue(this, v)
        }
        append('}')
    }

    fun array(items: List<Any?>): String = buildString {
        append('[')
        items.forEachIndexed { idx, item ->
            if (idx > 0) append(',')
            appendValue(this, item)
        }
        append(']')
    }

    fun rawJson(raw: String): RawJsonValue = RawJsonValue(raw)

    private fun appendValue(sb: StringBuilder, value: Any?) {
        when (value) {
            null -> sb.append("null")
            is RawJsonValue -> sb.append(value.json)
            is Boolean -> sb.append(if (value) "true" else "false")
            is Number -> sb.append(value.toString())
            is String -> sb.append(escapeString(value))
            is List<*> -> {
                sb.append('[')
                value.forEachIndexed { idx, item ->
                    if (idx > 0) sb.append(',')
                    appendValue(sb, item)
                }
                sb.append(']')
            }
            else -> sb.append(escapeString(value.toString()))
        }
    }

    data class RawJsonValue(val json: String)
}

/**
 * Standard Material 3 tablet modal frame (`420.dp`..`720.dp`) with non-overlapping vertical
 * scrollbar track and ascender/descender headroom on all labels.
 */
@Composable
fun TabletDialogFrame(
    title: String,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    confirmLabel: String? = "Apply",
    confirmEnabled: Boolean = true,
    onConfirm: (() -> Unit)? = null,
    dismissLabel: String = "Cancel",
    statusMessage: String? = null,
    isErrorStatus: Boolean = false,
    extraFooterActions: (@Composable RowScope.() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val scrollState = rememberScrollState()
    val showScrollbar by remember {
        derivedStateOf { scrollState.maxValue > 0 }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            modifier = modifier
                .padding(horizontal = 24.dp, vertical = 20.dp)
                .widthIn(min = 420.dp, max = 720.dp)
                .heightIn(max = 680.dp)
                .fillMaxWidth(),
            shape = RoundedCornerShape(16.dp),
            color = MaterialTheme.colorScheme.surface,
            tonalElevation = 6.dp,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 24.dp, vertical = 18.dp),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleLarge.copy(
                            fontWeight = FontWeight.SemiBold,
                            lineHeight = 30.sp,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (!subtitle.isNullOrBlank()) {
                        Spacer(modifier = Modifier.height(4.dp))
                        Text(
                            text = subtitle,
                            style = MaterialTheme.typography.bodySmall.copy(lineHeight = 18.sp),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }

                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

                Row(
                    modifier = Modifier
                        .weight(1f, fill = false)
                        .fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .verticalScroll(scrollState)
                            .padding(horizontal = 24.dp, vertical = 16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        content = content,
                    )

                    if (showScrollbar) {
                        ColumnScrollTrack(
                            scrollState = scrollState,
                            trackColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                            thumbColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.55f),
                            modifier = Modifier
                                .width(12.dp)
                                .heightIn(min = 120.dp, max = 500.dp)
                                .padding(vertical = 4.dp),
                        )
                    }
                }

                if (!statusMessage.isNullOrBlank()) {
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))
                    Text(
                        text = statusMessage,
                        style = MaterialTheme.typography.bodySmall.copy(lineHeight = 20.sp),
                        color = if (isErrorStatus) {
                            MaterialTheme.colorScheme.error
                        } else {
                            MaterialTheme.colorScheme.primary
                        },
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 24.dp, vertical = 8.dp),
                    )
                }

                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)

                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 20.dp, vertical = 14.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (extraFooterActions != null) {
                        extraFooterActions()
                        Spacer(modifier = Modifier.weight(1f))
                    }
                    OutlinedButton(
                        onClick = onDismiss,
                        modifier = Modifier.heightIn(min = 42.dp),
                    ) {
                        Text(text = dismissLabel, fontSize = 14.sp, lineHeight = 22.sp)
                    }
                    if (confirmLabel != null && onConfirm != null) {
                        Button(
                            onClick = onConfirm,
                            enabled = confirmEnabled,
                            modifier = Modifier.heightIn(min = 42.dp),
                        ) {
                            Text(text = confirmLabel, fontSize = 14.sp, lineHeight = 22.sp)
                        }
                    }
                }
            }
        }
    }
}

/**
 * Scrollable list container with a stationary outer border and reserved non-overlapping
 * scrollbar track (`12.dp` wide).
 */
@Composable
fun StationaryBorderedLazyList(
    modifier: Modifier = Modifier,
    height: Dp = 220.dp,
    emptyText: String = "No items available.",
    isEmpty: Boolean,
    listState: LazyListState = rememberLazyListState(),
    content: LazyListScope.() -> Unit,
) {
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .height(height),
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        if (isEmpty) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(16.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = emptyText,
                    style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 22.sp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        } else {
            val showScrollbar by remember {
                derivedStateOf {
                    listState.canScrollForward || listState.canScrollBackward
                }
            }
            Row(modifier = Modifier.fillMaxSize()) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight(),
                    contentPadding = PaddingValues(vertical = 4.dp),
                    content = content,
                )
                if (showScrollbar) {
                    LazyListScrollbarTrack(
                        listState = listState,
                        trackColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                        thumbColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f),
                        modifier = Modifier
                            .width(12.dp)
                            .fillMaxHeight(),
                    )
                }
            }
        }
    }
}

@Composable
internal fun DialogSectionLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelLarge.copy(
            fontWeight = FontWeight.SemiBold,
            lineHeight = 22.sp,
        ),
        color = MaterialTheme.colorScheme.onSurface,
        modifier = modifier.padding(top = 4.dp),
    )
}

@Composable
internal fun DialogRowLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 22.sp),
        color = MaterialTheme.colorScheme.onSurface,
        modifier = modifier,
    )
}

@Composable
internal fun DialogChipButton(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (selected) {
        Button(
            onClick = onClick,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            modifier = modifier.heightIn(min = 38.dp),
        ) {
            Text(text = label, fontSize = 13.sp, lineHeight = 20.sp)
        }
    } else {
        OutlinedButton(
            onClick = onClick,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            modifier = modifier.heightIn(min = 38.dp),
        ) {
            Text(text = label, fontSize = 13.sp, lineHeight = 20.sp)
        }
    }
}

@Composable
internal fun ActionTextButton(
    label: String,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    TextButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.heightIn(min = 38.dp),
    ) {
        Text(text = label, fontSize = 13.sp, lineHeight = 20.sp)
    }
}

@Composable
private fun ColumnScrollTrack(
    scrollState: ScrollState,
    trackColor: Color,
    thumbColor: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier.background(trackColor)) {
        val maxVal = scrollState.maxValue.toFloat().coerceAtLeast(1f)
        val viewport = size.height
        val total = viewport + maxVal
        val thumbFraction = (viewport / total).coerceIn(0.15f, 1f)
        val thumbH = (size.height * thumbFraction).coerceAtLeast(24f)
        val travel = (size.height - thumbH).coerceAtLeast(0f)
        val progress = (scrollState.value.toFloat() / maxVal).coerceIn(0f, 1f)
        val top = travel * progress
        val inset = 2.dp.toPx()
        drawRoundRect(
            color = thumbColor,
            topLeft = Offset(inset, top + inset),
            size = Size(
                width = (size.width - inset * 2f).coerceAtLeast(2f),
                height = (thumbH - inset * 2f).coerceAtLeast(8f),
            ),
            cornerRadius = CornerRadius(6f, 6f),
        )
    }
}

@Composable
private fun LazyListScrollbarTrack(
    listState: LazyListState,
    trackColor: Color,
    thumbColor: Color,
    modifier: Modifier = Modifier,
) {
    val thumbFraction by remember {
        derivedStateOf {
            val info = listState.layoutInfo
            val total = info.totalItemsCount.coerceAtLeast(1)
            val visible = info.visibleItemsInfo.size.coerceAtLeast(1)
            (visible.toFloat() / total.toFloat()).coerceIn(0.12f, 1f)
        }
    }
    val scrollProgress by remember {
        derivedStateOf {
            val info = listState.layoutInfo
            val total = info.totalItemsCount
            val visible = info.visibleItemsInfo.size
            val maxFirst = (total - visible).coerceAtLeast(1)
            (listState.firstVisibleItemIndex.toFloat() / maxFirst.toFloat()).coerceIn(0f, 1f)
        }
    }

    Canvas(modifier = modifier.background(trackColor)) {
        val thumbH = (size.height * thumbFraction).coerceAtLeast(24f)
        val travel = (size.height - thumbH).coerceAtLeast(0f)
        val top = travel * scrollProgress
        val inset = 2.dp.toPx()
        drawRoundRect(
            color = thumbColor,
            topLeft = Offset(inset, top + inset),
            size = Size(
                width = (size.width - inset * 2f).coerceAtLeast(2f),
                height = (thumbH - inset * 2f).coerceAtLeast(8f),
            ),
            cornerRadius = CornerRadius(6f, 6f),
        )
    }
}
