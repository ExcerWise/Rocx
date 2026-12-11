package dev.rocx.panes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.FormatClear
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.ui.AscenderSafeText
import dev.rocx.ui.BorderedScrollList
import dev.rocx.ui.ScrollbarContainer

/**
 * Document outline navigation pane listing headings from `navigation` snapshot JSON and jumping
 * to the heading paragraph and page when tapped.
 */
@Composable
fun NavigationPane(
    snapshot: NavigationPaneSnapshot,
    isBusy: Boolean,
    onJumpToHeading: (NavigationHeadingItem) -> Unit,
    modifier: Modifier = Modifier,
) {
    var filterQuery by remember { mutableStateOf("") }
    val filteredHeadings = remember(snapshot.headings, filterQuery) {
        val q = filterQuery.trim()
        if (q.isEmpty()) {
            snapshot.headings
        } else {
            snapshot.headings.filter { it.title.contains(q, ignoreCase = true) }
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AscenderSafeText(
                    text = "Headings: ${snapshot.headings.size}",
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                )
                AscenderSafeText(
                    text = "${snapshot.totalPages} pages",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        OutlinedTextField(
            value = filterQuery,
            onValueChange = { filterQuery = it },
            singleLine = true,
            leadingIcon = {
                Icon(
                    imageVector = Icons.Outlined.Search,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
            },
            placeholder = {
                AscenderSafeText(text = "Filter headings...", fontSize = 13.sp)
            },
            modifier = Modifier.fillMaxWidth(),
        )

        BorderedScrollList(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            isEmpty = filteredHeadings.isEmpty(),
            emptyContent = {
                AscenderSafeText(
                    text = if (snapshot.headings.isEmpty()) {
                        "No headings found in this document. Apply Heading 1-9 styles to populate the outline."
                    } else {
                        "No headings match \"$filterQuery\"."
                    },
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            },
        ) {
            items(
                items = filteredHeadings,
                key = { "${it.targetParagraphId}_${it.pageIndex}_${it.level}" },
            ) { heading ->
                val indentDp = ((heading.level - 1).coerceIn(0, 6) * 12).dp
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !isBusy) { onJumpToHeading(heading) }
                        .padding(
                            start = 12.dp + indentDp,
                            end = 12.dp,
                            top = 10.dp,
                            bottom = 10.dp,
                        ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    AscenderSafeText(
                        text = "H${heading.level}",
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    AscenderSafeText(
                        text = heading.title.ifBlank { "(Untitled heading)" },
                        fontSize = 13.sp,
                        fontWeight = if (heading.level <= 2) FontWeight.Medium else FontWeight.Normal,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    AscenderSafeText(
                        text = "p.${heading.pageNumber}",
                        fontSize = 11.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                HorizontalDivider(
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f),
                )
            }
        }
    }
}

private enum class StyleFilterKind(val id: String, val label: String) {
    ALL("all", "All"),
    PARAGRAPH("paragraph", "Paragraph"),
    CHARACTER("character", "Character"),
}

/**
 * Styles gallery pane showing active paragraph/character styles, category filter, and one-tap
 * `style.apply` + `text.clearFormatting`.
 */
@Composable
fun StylesPane(
    snapshot: StylesPaneSnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var filterKind by remember { mutableStateOf(StyleFilterKind.ALL) }
    var searchQuery by remember { mutableStateOf("") }

    val visibleStyles = remember(snapshot.styles, filterKind, searchQuery) {
        val q = searchQuery.trim()
        snapshot.styles.filter { item ->
            val kindOk = when (filterKind) {
                StyleFilterKind.ALL -> item.kind == "paragraph" || item.kind == "character"
                StyleFilterKind.PARAGRAPH -> item.kind == "paragraph"
                StyleFilterKind.CHARACTER -> item.kind == "character"
            }
            val queryOk = q.isEmpty() ||
                item.name.contains(q, ignoreCase = true) ||
                item.styleId.contains(q, ignoreCase = true)
            kindOk && queryOk
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(10.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                AscenderSafeText(
                    text = "Paragraph: ${snapshot.activeParagraphStyleId}",
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                AscenderSafeText(
                    text = "Character: ${snapshot.activeCharacterStyleId ?: "Default Paragraph Font"}",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            StyleFilterKind.entries.forEach { kind ->
                FilterChip(
                    selected = filterKind == kind,
                    onClick = { filterKind = kind },
                    label = {
                        AscenderSafeText(text = kind.label, fontSize = 12.sp)
                    },
                )
            }
        }

        OutlinedTextField(
            value = searchQuery,
            onValueChange = { searchQuery = it },
            singleLine = true,
            leadingIcon = {
                Icon(
                    imageVector = Icons.Outlined.Search,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
            },
            placeholder = {
                AscenderSafeText(text = "Search styles...", fontSize = 13.sp)
            },
            modifier = Modifier.fillMaxWidth(),
        )

        BorderedScrollList(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            isEmpty = visibleStyles.isEmpty(),
            emptyContent = {
                AscenderSafeText(
                    text = "No matching styles.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            },
        ) {
            items(
                items = visibleStyles,
                key = { "${it.kind}_${it.styleId}" },
            ) { style ->
                val isActive = style.styleId == snapshot.activeParagraphStyleId ||
                    style.styleId == snapshot.activeCharacterStyleId
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !isBusy) {
                            onExecuteCommand(
                                "style.apply",
                                """{"styleId":${jsonQuote(style.styleId)}}""",
                            )
                        }
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        AscenderSafeText(
                            text = style.name,
                            fontSize = 13.sp,
                            fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Normal,
                            color = if (isActive) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.onSurface
                            },
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        AscenderSafeText(
                            text = style.kind.replaceFirstChar { it.uppercase() },
                            fontSize = 11.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (isActive) {
                        Icon(
                            imageVector = Icons.Outlined.Check,
                            contentDescription = "Active style",
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
                HorizontalDivider(
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f),
                )
            }
        }

        OutlinedButton(
            onClick = { onExecuteCommand("text.clearFormatting", "{}") },
            enabled = !isBusy,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Icon(
                imageVector = Icons.Outlined.FormatClear,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
            )
            Spacer(modifier = Modifier.width(6.dp))
            AscenderSafeText(text = "Clear Direct Formatting", fontSize = 13.sp)
        }
    }
}

/**
 * Style Inspector pane visualizing paragraph/character styles, inheritance chain, and direct
 * paragraph/run overrides with clear-formatting actions.
 */
@Composable
fun StyleInspectorPane(
    snapshot: StyleInspectorSnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    ScrollbarContainer(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        InspectorSectionCard(title = "Paragraph Formatting") {
            AscenderSafeText(
                text = "Style: ${snapshot.paragraphStyleName ?: snapshot.paragraphStyleId}",
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
            )
            AscenderSafeText(
                text = "ID: ${snapshot.paragraphStyleId}",
                fontSize = 11.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (snapshot.inheritanceChain.isNotEmpty()) {
                Spacer(modifier = Modifier.height(4.dp))
                AscenderSafeText(
                    text = "Inheritance: ${snapshot.inheritanceChain.joinToString(" -> ")}",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        InspectorSectionCard(title = "Character Formatting") {
            AscenderSafeText(
                text = "Character Style: ${snapshot.characterStyleId ?: "Default Paragraph Font"}",
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
            )
        }

        InspectorSectionCard(title = "Direct Paragraph Overrides") {
            if (snapshot.directParagraphOverrides.isEmpty()) {
                AscenderSafeText(
                    text = "None",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                snapshot.directParagraphOverrides.forEach { prop ->
                    AscenderSafeText(
                        text = "• $prop",
                        fontSize = 12.sp,
                    )
                }
            }
        }

        InspectorSectionCard(title = "Direct Text Overrides") {
            if (snapshot.directRunOverrides.isEmpty()) {
                AscenderSafeText(
                    text = "None",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                snapshot.directRunOverrides.forEach { prop ->
                    AscenderSafeText(
                        text = "• $prop",
                        fontSize = 12.sp,
                    )
                }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedButton(
                onClick = { onExecuteCommand("text.clearFormatting", "{}") },
                enabled = !isBusy && snapshot.hasDirectFormatting,
                modifier = Modifier.weight(1f),
            ) {
                AscenderSafeText(text = "Clear Direct", fontSize = 12.sp)
            }
            OutlinedButton(
                onClick = { onExecuteCommand("style.apply", """{"styleId":"Normal"}""") },
                enabled = !isBusy,
                modifier = Modifier.weight(1f),
            ) {
                AscenderSafeText(text = "Reset Normal", fontSize = 12.sp)
            }
        }
    }
}

@Composable
private fun InspectorSectionCard(
    title: String,
    content: @Composable () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            AscenderSafeText(
                text = title,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.primary,
            )
            content()
        }
    }
}
