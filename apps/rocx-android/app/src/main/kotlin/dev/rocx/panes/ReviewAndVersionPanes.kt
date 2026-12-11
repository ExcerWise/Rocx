package dev.rocx.panes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Reply
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.RemoveDone
import androidx.compose.material.icons.outlined.Restore
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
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

/**
 * Threaded Comments side pane supporting creation, inline replies, resolve/reopen, deletion,
 * and visibility toggle.
 */
@Composable
fun CommentsPane(
    snapshot: CommentsPaneSnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var newCommentText by remember { mutableStateOf("") }
    val replyDrafts = remember { mutableStateMapOf<String, String>() }
    var expandedReplyId by remember { mutableStateOf<String?>(null) }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            AscenderSafeText(
                text = "Show Comments",
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
            )
            Switch(
                checked = snapshot.showComments,
                onCheckedChange = { checked ->
                    onExecuteCommand(
                        "review.setMarkupFilter",
                        """{"showComments":$checked}""",
                    )
                },
                enabled = !isBusy,
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = newCommentText,
                onValueChange = { newCommentText = it },
                singleLine = true,
                enabled = !isBusy && snapshot.canAddComment,
                placeholder = {
                    AscenderSafeText(text = "Add a comment...", fontSize = 13.sp)
                },
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = {
                    val trimmed = newCommentText.trim()
                    if (trimmed.isNotEmpty()) {
                        onExecuteCommand("comment.create", """{"text":${jsonQuote(trimmed)}}""")
                        newCommentText = ""
                    }
                },
                enabled = !isBusy && snapshot.canAddComment && newCommentText.trim().isNotEmpty(),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Add,
                    contentDescription = "Add Comment",
                    modifier = Modifier.size(18.dp),
                )
            }
        }

        BorderedScrollList(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            isEmpty = snapshot.threads.isEmpty(),
            emptyContent = {
                AscenderSafeText(
                    text = "No comments in this document.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            },
        ) {
            items(
                items = snapshot.threads,
                key = { it.id },
            ) { thread ->
                val isActive = thread.id == snapshot.activeCommentId
                val replyOpen = expandedReplyId == thread.id
                val replyText = replyDrafts[thread.id].orEmpty()

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        AscenderSafeText(
                            text = thread.author.ifBlank { "Reviewer" },
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = if (isActive) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.onSurface
                            },
                            modifier = Modifier.weight(1f),
                        )
                        if (thread.anchorPage != null) {
                            AscenderSafeText(
                                text = "p.${thread.anchorPage}",
                                fontSize = 11.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        if (thread.resolved) {
                            Surface(
                                shape = RoundedCornerShape(4.dp),
                                color = MaterialTheme.colorScheme.secondaryContainer,
                            ) {
                                AscenderSafeText(
                                    text = "Resolved",
                                    fontSize = 10.sp,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                )
                            }
                        }
                    }

                    AscenderSafeText(
                        text = thread.text,
                        fontSize = 13.sp,
                    )

                    if (thread.replies.isNotEmpty()) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(start = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            thread.replies.forEach { reply ->
                                Surface(
                                    shape = RoundedCornerShape(6.dp),
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Column(modifier = Modifier.padding(8.dp)) {
                                        AscenderSafeText(
                                            text = reply.author.ifBlank { "Reviewer" },
                                            fontSize = 11.sp,
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                        AscenderSafeText(
                                            text = reply.text,
                                            fontSize = 12.sp,
                                        )
                                    }
                                }
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = {
                                expandedReplyId = if (replyOpen) null else thread.id
                            },
                            enabled = !isBusy,
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                            modifier = Modifier.heightIn(min = 30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.Reply,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp),
                            )
                            Spacer(modifier = Modifier.width(4.dp))
                            AscenderSafeText(text = "Reply", fontSize = 12.sp)
                        }

                        TextButton(
                            onClick = {
                                val cmd = if (thread.resolved) "comment.reopen" else "comment.resolve"
                                onExecuteCommand(cmd, """{"commentId":${jsonQuote(thread.id)}}""")
                            },
                            enabled = !isBusy,
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                            modifier = Modifier.heightIn(min = 30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Check,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp),
                            )
                            Spacer(modifier = Modifier.width(4.dp))
                            AscenderSafeText(
                                text = if (thread.resolved) "Reopen" else "Resolve",
                                fontSize = 12.sp,
                            )
                        }

                        Spacer(modifier = Modifier.weight(1f))

                        IconButton(
                            onClick = {
                                onExecuteCommand(
                                    "comment.delete",
                                    """{"commentId":${jsonQuote(thread.id)}}""",
                                )
                            },
                            enabled = !isBusy,
                            modifier = Modifier.size(30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Delete,
                                contentDescription = "Delete comment",
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }

                    if (replyOpen) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            OutlinedTextField(
                                value = replyText,
                                onValueChange = { replyDrafts[thread.id] = it },
                                singleLine = true,
                                enabled = !isBusy,
                                placeholder = {
                                    AscenderSafeText(text = "Write a reply...", fontSize = 12.sp)
                                },
                                modifier = Modifier.weight(1f),
                            )
                            OutlinedButton(
                                onClick = {
                                    val trimmed = replyText.trim()
                                    if (trimmed.isNotEmpty()) {
                                        onExecuteCommand(
                                            "comment.reply",
                                            """{"parentCommentId":${jsonQuote(thread.id)},"text":${jsonQuote(trimmed)}}""",
                                        )
                                        replyDrafts.remove(thread.id)
                                        expandedReplyId = null
                                    }
                                },
                                enabled = !isBusy && replyText.trim().isNotEmpty(),
                            ) {
                                AscenderSafeText(text = "Send", fontSize = 12.sp)
                            }
                        }
                    }
                }
                HorizontalDivider(
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                )
            }
        }
    }
}

private enum class MarkupModeOption(val id: String, val label: String) {
    ALL("allMarkup", "All Markup"),
    SIMPLE("simpleMarkup", "Simple"),
    NONE("noMarkup", "No Markup"),
    ORIGINAL("original", "Original"),
}

/**
 * Reviewing & Track Changes side pane with Track Changes toggle, markup view mode, markup filter
 * chips, Accept/Reject All, and per-revision group accept/reject controls.
 */
@Composable
fun ReviewingPane(
    snapshot: ReviewingPaneSnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                AscenderSafeText(
                    text = "Track Changes",
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Switch(
                    checked = snapshot.trackChanges,
                    onCheckedChange = { enabled ->
                        onExecuteCommand(
                            "review.toggleTrackChanges",
                            """{"enabled":$enabled}""",
                        )
                    },
                    enabled = !isBusy,
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            MarkupModeOption.entries.forEach { mode ->
                FilterChip(
                    selected = snapshot.markupMode == mode.id,
                    onClick = {
                        onExecuteCommand("review.setMarkupMode", """{"mode":${jsonQuote(mode.id)}}""")
                    },
                    enabled = !isBusy,
                    label = { AscenderSafeText(text = mode.label, fontSize = 11.sp) },
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            FilterChip(
                selected = snapshot.showInsertionsAndDeletions,
                onClick = {
                    val next = !snapshot.showInsertionsAndDeletions
                    onExecuteCommand(
                        "review.setMarkupFilter",
                        """{"showInsertionsDeletions":$next}""",
                    )
                },
                enabled = !isBusy,
                label = { AscenderSafeText(text = "Ins/Del", fontSize = 11.sp) },
            )
            FilterChip(
                selected = snapshot.showFormatting,
                onClick = {
                    val next = !snapshot.showFormatting
                    onExecuteCommand(
                        "review.setMarkupFilter",
                        """{"showFormatting":$next}""",
                    )
                },
                enabled = !isBusy,
                label = { AscenderSafeText(text = "Formatting", fontSize = 11.sp) },
            )
            FilterChip(
                selected = snapshot.showComments,
                onClick = {
                    val next = !snapshot.showComments
                    onExecuteCommand(
                        "review.setMarkupFilter",
                        """{"showComments":$next}""",
                    )
                },
                enabled = !isBusy,
                label = { AscenderSafeText(text = "Comments", fontSize = 11.sp) },
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            OutlinedButton(
                onClick = { onExecuteCommand("review.prevChange", "{}") },
                enabled = !isBusy && snapshot.groups.isNotEmpty(),
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                modifier = Modifier.weight(1f),
            ) {
                AscenderSafeText(text = "Prev", fontSize = 12.sp)
            }
            OutlinedButton(
                onClick = { onExecuteCommand("review.nextChange", "{}") },
                enabled = !isBusy && snapshot.groups.isNotEmpty(),
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                modifier = Modifier.weight(1f),
            ) {
                AscenderSafeText(text = "Next", fontSize = 12.sp)
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            OutlinedButton(
                onClick = { onExecuteCommand("review.acceptAll", "{}") },
                enabled = !isBusy && snapshot.groups.any { !it.locked },
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                modifier = Modifier.weight(1f),
            ) {
                Icon(
                    imageVector = Icons.Outlined.DoneAll,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(modifier = Modifier.width(4.dp))
                AscenderSafeText(text = "Accept All", fontSize = 12.sp)
            }
            OutlinedButton(
                onClick = { onExecuteCommand("review.rejectAll", "{}") },
                enabled = !isBusy && snapshot.groups.any { !it.locked },
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                modifier = Modifier.weight(1f),
            ) {
                Icon(
                    imageVector = Icons.Outlined.RemoveDone,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(modifier = Modifier.width(4.dp))
                AscenderSafeText(text = "Reject All", fontSize = 12.sp)
            }
        }

        BorderedScrollList(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            isEmpty = snapshot.groups.isEmpty(),
            emptyContent = {
                AscenderSafeText(
                    text = "No tracked changes visible.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            },
        ) {
            items(
                items = snapshot.groups,
                key = { it.groupId },
            ) { group ->
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        AscenderSafeText(
                            text = "${group.kind.replaceFirstChar { it.uppercase() }} • ${group.author}",
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        AscenderSafeText(
                            text = "${group.atomCount}x",
                            fontSize = 11.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (group.summary.isNotBlank()) {
                        AscenderSafeText(
                            text = group.summary,
                            fontSize = 12.sp,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TextButton(
                            onClick = {
                                onExecuteCommand(
                                    "review.acceptChange",
                                    """{"groupId":${group.groupId}}""",
                                )
                            },
                            enabled = !isBusy && !group.locked,
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                            modifier = Modifier.heightIn(min = 30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Check,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp),
                            )
                            Spacer(modifier = Modifier.width(4.dp))
                            AscenderSafeText(text = "Accept", fontSize = 12.sp)
                        }
                        TextButton(
                            onClick = {
                                onExecuteCommand(
                                    "review.rejectChange",
                                    """{"groupId":${group.groupId}}""",
                                )
                            },
                            enabled = !isBusy && !group.locked,
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                            modifier = Modifier.heightIn(min = 30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp),
                            )
                            Spacer(modifier = Modifier.width(4.dp))
                            AscenderSafeText(text = "Reject", fontSize = 12.sp)
                        }
                    }
                }
                HorizontalDivider(
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                )
            }
        }
    }
}

/**
 * Version History side pane supporting saving named versions, pinning/unpinning, restoring into
 * current document, and deleting snapshots.
 */
@Composable
fun VersionHistoryPane(
    snapshot: VersionHistorySnapshot,
    isBusy: Boolean,
    onExecuteCommand: (commandId: String, paramsJson: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var versionLabel by remember { mutableStateOf("") }

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (!snapshot.hasVersionStore) {
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth(),
            ) {
                AscenderSafeText(
                    text = snapshot.disabledReason?.takeIf { it.isNotBlank() }
                        ?: "Version history is not available for this unsaved or temporary document.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(12.dp),
                )
            }
            Spacer(modifier = Modifier.weight(1f))
            return
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = versionLabel,
                onValueChange = { versionLabel = it },
                singleLine = true,
                enabled = !isBusy && snapshot.canSaveNamed,
                placeholder = {
                    AscenderSafeText(text = "Snapshot label...", fontSize = 13.sp)
                },
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = {
                    val trimmed = versionLabel.trim()
                    if (trimmed.isNotEmpty()) {
                        onExecuteCommand("version.saveNamed", """{"label":${jsonQuote(trimmed)}}""")
                        versionLabel = ""
                    }
                },
                enabled = !isBusy && snapshot.canSaveNamed && versionLabel.trim().isNotEmpty(),
            ) {
                AscenderSafeText(text = "Save", fontSize = 13.sp)
            }
        }

        BorderedScrollList(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            isEmpty = snapshot.versions.isEmpty(),
            emptyContent = {
                AscenderSafeText(
                    text = "No saved versions yet.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            },
        ) {
            items(
                items = snapshot.versions,
                key = { it.versionId },
            ) { version ->
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        AscenderSafeText(
                            text = version.label?.takeIf { it.isNotBlank() }
                                ?: "${version.kind} snapshot",
                            fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(
                            onClick = {
                                onExecuteCommand(
                                    "version.setPinned",
                                    """{"versionId":${jsonQuote(version.versionId)},"pinned":${!version.pinned}}""",
                                )
                            },
                            enabled = !isBusy,
                            modifier = Modifier.size(30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.PushPin,
                                contentDescription = if (version.pinned) "Unpin version" else "Pin version",
                                tint = if (version.pinned) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }

                    AscenderSafeText(
                        text = "${version.author} • ${(version.byteLen / 1024L).coerceAtLeast(1L)} KB",
                        fontSize = 11.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        OutlinedButton(
                            onClick = {
                                onExecuteCommand(
                                    "version.restoreIntoCurrent",
                                    """{"versionId":${jsonQuote(version.versionId)}}""",
                                )
                            },
                            enabled = !isBusy && snapshot.canRestoreIntoCurrent,
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                            modifier = Modifier.heightIn(min = 30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Restore,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp),
                            )
                            Spacer(modifier = Modifier.width(4.dp))
                            AscenderSafeText(text = "Restore", fontSize = 12.sp)
                        }
                        Spacer(modifier = Modifier.weight(1f))
                        IconButton(
                            onClick = {
                                onExecuteCommand(
                                    "version.delete",
                                    """{"versionId":${jsonQuote(version.versionId)}}""",
                                )
                            },
                            enabled = !isBusy,
                            modifier = Modifier.size(30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Delete,
                                contentDescription = "Delete version",
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                }
                HorizontalDivider(
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                )
            }
        }
    }
}
