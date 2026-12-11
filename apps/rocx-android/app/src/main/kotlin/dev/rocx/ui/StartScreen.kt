package dev.rocx.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.NoteAdd
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.LightMode
import androidx.compose.material.icons.outlined.Restore
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.rocx.io.RecentDocumentEntry
import uniffi.rocx_android.AndroidEditionInfo

/**
 * Tablet-friendly start screen offering Blank Document, SAF Open Document, New Window,
 * AutoRecover draft banner, Dark UI / Settings / About controls, edition header,
 * and a stationary-bordered Recent Documents list with a dedicated scrollbar track.
 */
@Composable
fun StartScreen(
    editionInfo: AndroidEditionInfo,
    recentDocuments: List<RecentDocumentEntry>,
    isBusy: Boolean,
    onNewBlankDocument: () -> Unit,
    onOpenDocument: () -> Unit,
    onNewWindow: () -> Unit,
    onOpenRecent: (RecentDocumentEntry) -> Unit,
    onRemoveRecent: (RecentDocumentEntry) -> Unit,
    onClearRecent: () -> Unit,
    modifier: Modifier = Modifier,
    recoverableDraftCount: Int = 0,
    onOpenRecoveryPrompt: () -> Unit = {},
    darkUi: Boolean = false,
    onToggleDarkUi: (Boolean) -> Unit = {},
    onOpenSettings: () -> Unit = {},
    onOpenAbout: () -> Unit = {},
) {
    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .padding(24.dp),
    ) {
        val isWide = maxWidth >= 720.dp

        Column(modifier = Modifier.fillMaxSize()) {
            EditionHeader(
                editionInfo = editionInfo,
                darkUi = darkUi,
                onToggleDarkUi = onToggleDarkUi,
                onOpenSettings = onOpenSettings,
                onOpenAbout = onOpenAbout,
                modifier = Modifier.fillMaxWidth(),
            )

            if (recoverableDraftCount > 0) {
                Spacer(modifier = Modifier.height(12.dp))
                RecoveryBanner(
                    draftCount = recoverableDraftCount,
                    enabled = !isBusy,
                    onReviewDrafts = onOpenRecoveryPrompt,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            Spacer(modifier = Modifier.height(20.dp))

            if (isWide) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(24.dp),
                ) {
                    StartActionsPane(
                        isBusy = isBusy,
                        onNewBlankDocument = onNewBlankDocument,
                        onOpenDocument = onOpenDocument,
                        onNewWindow = onNewWindow,
                        modifier = Modifier.width(300.dp),
                    )
                    RecentDocumentsPane(
                        recentDocuments = recentDocuments,
                        isBusy = isBusy,
                        onOpenRecent = onOpenRecent,
                        onRemoveRecent = onRemoveRecent,
                        onClearRecent = onClearRecent,
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxHeight(),
                    )
                }
            } else {
                StartActionsPane(
                    isBusy = isBusy,
                    onNewBlankDocument = onNewBlankDocument,
                    onOpenDocument = onOpenDocument,
                    onNewWindow = onNewWindow,
                    modifier = Modifier.fillMaxWidth(),
                )
                Spacer(modifier = Modifier.height(16.dp))
                RecentDocumentsPane(
                    recentDocuments = recentDocuments,
                    isBusy = isBusy,
                    onOpenRecent = onOpenRecent,
                    onRemoveRecent = onRemoveRecent,
                    onClearRecent = onClearRecent,
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                )
            }
        }
    }
}

@Composable
private fun EditionHeader(
    editionInfo: AndroidEditionInfo,
    darkUi: Boolean,
    onToggleDarkUi: (Boolean) -> Unit,
    onOpenSettings: () -> Unit,
    onOpenAbout: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = editionInfo.displayName,
                    style = MaterialTheme.typography.headlineSmall.copy(
                        fontWeight = FontWeight.SemiBold,
                        lineHeight = 32.sp,
                    ),
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = "Open-source word processor for Android tablets",
                    style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 20.sp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            IconButton(onClick = { onToggleDarkUi(!darkUi) }) {
                Icon(
                    imageVector = if (darkUi) Icons.Outlined.LightMode else Icons.Outlined.DarkMode,
                    contentDescription = if (darkUi) "Light UI" else "Dark UI",
                )
            }
            IconButton(onClick = onOpenSettings) {
                Icon(
                    imageVector = Icons.Outlined.Settings,
                    contentDescription = "Settings",
                )
            }
            IconButton(onClick = onOpenAbout) {
                Icon(
                    imageVector = Icons.Outlined.Info,
                    contentDescription = "About",
                )
            }
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = if (editionInfo.isCommunity) {
                    MaterialTheme.colorScheme.secondaryContainer
                } else {
                    MaterialTheme.colorScheme.primaryContainer
                },
            ) {
                Text(
                    text = if (editionInfo.isCommunity) "Community" else "Pro",
                    style = MaterialTheme.typography.labelLarge.copy(lineHeight = 20.sp),
                    color = if (editionInfo.isCommunity) {
                        MaterialTheme.colorScheme.onSecondaryContainer
                    } else {
                        MaterialTheme.colorScheme.onPrimaryContainer
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                )
            }
        }
    }
}

@Composable
private fun RecoveryBanner(
    draftCount: Int,
    enabled: Boolean,
    onReviewDrafts: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.7f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.tertiary.copy(alpha = 0.4f)),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Restore,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onTertiaryContainer,
            )
            Text(
                text = if (draftCount == 1) {
                    "1 AutoRecover draft is available from a previous session."
                } else {
                    "$draftCount AutoRecover drafts are available from previous sessions."
                },
                style = MaterialTheme.typography.bodyMedium.copy(
                    fontWeight = FontWeight.Medium,
                    lineHeight = 20.sp,
                ),
                color = MaterialTheme.colorScheme.onTertiaryContainer,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = onReviewDrafts,
                enabled = enabled,
                modifier = Modifier.heightIn(min = 38.dp),
            ) {
                Text(text = "Review Drafts", fontSize = 13.sp, lineHeight = 20.sp)
            }
        }
    }
}

@Composable
private fun StartActionsPane(
    isBusy: Boolean,
    onNewBlankDocument: () -> Unit,
    onOpenDocument: () -> Unit,
    onNewWindow: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Start",
                style = MaterialTheme.typography.titleMedium.copy(
                    fontWeight = FontWeight.SemiBold,
                    lineHeight = 24.sp,
                ),
            )
            Button(
                onClick = onNewBlankDocument,
                enabled = !isBusy,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.NoteAdd,
                    contentDescription = null,
                    modifier = Modifier.size(20.dp),
                )
                Spacer(modifier = Modifier.width(8.dp))
                Text(
                    text = "Blank Document",
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                )
            }
            OutlinedButton(
                onClick = onOpenDocument,
                enabled = !isBusy,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.FolderOpen,
                    contentDescription = null,
                    modifier = Modifier.size(20.dp),
                )
                Spacer(modifier = Modifier.width(8.dp))
                Text(
                    text = "Open Document",
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                )
            }
            OutlinedButton(
                onClick = onNewWindow,
                enabled = !isBusy,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = null,
                    modifier = Modifier.size(20.dp),
                )
                Spacer(modifier = Modifier.width(8.dp))
                Text(
                    text = "New Window",
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                )
            }
        }
    }
}

@Composable
private fun RecentDocumentsPane(
    recentDocuments: List<RecentDocumentEntry>,
    isBusy: Boolean,
    onOpenRecent: (RecentDocumentEntry) -> Unit,
    onRemoveRecent: (RecentDocumentEntry) -> Unit,
    onClearRecent: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val listState = rememberLazyListState()

    Column(modifier = modifier) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = "Recent Documents",
                style = MaterialTheme.typography.titleMedium.copy(
                    fontWeight = FontWeight.SemiBold,
                    lineHeight = 24.sp,
                ),
            )
            if (recentDocuments.isNotEmpty()) {
                TextButton(
                    onClick = onClearRecent,
                    enabled = !isBusy,
                ) {
                    Text(
                        text = "Clear",
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                    )
                }
            }
        }

        // Stationary outer border wrapping the scrolling LazyColumn and non-overlapping scrollbar.
        Surface(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            color = MaterialTheme.colorScheme.surface,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        ) {
            if (recentDocuments.isEmpty()) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(24.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = "No recent documents yet. Open or create a document to start.",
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
                    ) {
                        items(
                            items = recentDocuments,
                            key = { it.uriString },
                        ) { entry ->
                            RecentDocumentRow(
                                entry = entry,
                                enabled = !isBusy,
                                onClick = { onOpenRecent(entry) },
                                onRemove = { onRemoveRecent(entry) },
                            )
                            HorizontalDivider(
                                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                            )
                        }
                    }

                    if (showScrollbar) {
                        LazyListVerticalScrollbar(
                            listState = listState,
                            trackColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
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
}

@Composable
private fun RecentDocumentRow(
    entry: RecentDocumentEntry,
    enabled: Boolean,
    onClick: () -> Unit,
    onRemove: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.Outlined.Description,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(22.dp),
        )
        Spacer(modifier = Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = entry.displayName,
                style = MaterialTheme.typography.bodyLarge.copy(
                    fontWeight = FontWeight.Medium,
                    lineHeight = 22.sp,
                ),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(modifier = Modifier.height(2.dp))
            Text(
                text = entry.formatId.uppercase(),
                style = MaterialTheme.typography.labelMedium.copy(lineHeight = 18.sp),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        IconButton(
            onClick = onRemove,
            enabled = enabled,
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = "Remove from recent",
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

@Composable
private fun LazyListVerticalScrollbar(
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
        val thumbH = (size.height * thumbFraction).coerceAtLeast(28f)
        val travel = (size.height - thumbH).coerceAtLeast(0f)
        val top = travel * scrollProgress
        val inset = 2.dp.toPx()
        drawRoundRect(
            color = thumbColor,
            topLeft = Offset(inset, top + inset),
            size = Size((size.width - inset * 2f).coerceAtLeast(2f), (thumbH - inset * 2f).coerceAtLeast(8f)),
            cornerRadius = CornerRadius(6f, 6f),
        )
    }
}
