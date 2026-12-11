package dev.rocx.recovery

import android.content.Context
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidRecoverableDraft
import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/**
 * Coordinates AutoRecover draft flushing, discovery, restoration, and cleanup across
 * Android lifecycle events and [AndroidAppRuntime].
 */
object AutoRecoverCoordinator {
    const val RECOVERY_SUBDIR: String = "recovery"

    private val DOCUMENT_ID_REGEX = Regex("^[A-Za-z0-9_-]{1,64}$")
    private val TIMESTAMP_FORMATTER: DateTimeFormatter =
        DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

    /**
     * Returns `true` when [documentId] matches the safe `rocx_recovery::DocumentId` pattern
     * (`[A-Za-z0-9_-]{1,64}`).
     */
    fun isValidDocumentId(documentId: String): Boolean =
        DOCUMENT_ID_REGEX.matches(documentId.trim())

    /**
     * Trims and validates [documentId], throwing [IllegalArgumentException] on traversal or
     * malformed characters.
     */
    fun validateDocumentId(documentId: String): String {
        val trimmed = documentId.trim()
        require(DOCUMENT_ID_REGEX.matches(trimmed)) {
            "Invalid recovery documentId `$documentId`"
        }
        return trimmed
    }

    /**
     * Validates that [recoveryDir] is non-blank and normalizes whitespace.
     */
    fun validateRecoveryDir(recoveryDir: String): String {
        val trimmed = recoveryDir.trim()
        require(trimmed.isNotEmpty()) { "recoveryDir must not be blank" }
        return trimmed
    }

    /**
     * Pure Kotlin helper resolving the `recovery` subdirectory under [filesDir].
     */
    fun resolveRecoveryDir(filesDir: File, ensureCreated: Boolean = true): File {
        val dir = File(filesDir, RECOVERY_SUBDIR)
        if (ensureCreated && !dir.exists()) {
            dir.mkdirs()
        }
        return dir
    }

    /**
     * Formats a Unix epoch timestamp in seconds for UI display.
     */
    fun formatSavedTimestamp(savedAtEpochSecs: ULong, zoneId: ZoneId = ZoneId.systemDefault()): String {
        if (savedAtEpochSecs == 0UL) return "Unknown"
        val secs = savedAtEpochSecs.toLong().coerceAtLeast(0L)
        return runCatching {
            TIMESTAMP_FORMATTER.format(Instant.ofEpochSecond(secs).atZone(zoneId))
        }.getOrDefault("Unknown")
    }

    /**
     * Returns (creating if needed) the app-private AutoRecover storage directory path.
     */
    fun recoveryDir(context: Context): String =
        resolveRecoveryDir(context.filesDir, ensureCreated = true).absolutePath

    /**
     * Flushes a verified AutoRecover snapshot for [doc] into [recoveryDir].
     */
    fun flushDraft(doc: AndroidDocumentHandle, recoveryDir: String): String {
        val validDir = validateRecoveryDir(recoveryDir)
        File(validDir).mkdirs()
        return doc.flushRecoveryDraft(validDir)
    }

    /**
     * Lists verified newest-first recoverable drafts inside [recoveryDir].
     */
    fun listDrafts(runtime: AndroidAppRuntime, recoveryDir: String): List<AndroidRecoverableDraft> {
        val validDir = validateRecoveryDir(recoveryDir)
        val dir = File(validDir)
        if (!dir.exists()) return emptyList()
        return runtime.listRecoverableDrafts(validDir)
    }

    /**
     * Restores the verified AutoRecover draft for [docId] into a live [AndroidDocumentHandle].
     */
    fun restoreDraft(
        runtime: AndroidAppRuntime,
        recoveryDir: String,
        docId: String,
    ): AndroidDocumentHandle {
        val validDir = validateRecoveryDir(recoveryDir)
        val validId = validateDocumentId(docId)
        return runtime.restoreRecoverableDraft(validDir, validId)
    }

    /**
     * Discards all AutoRecover snapshots and lock state for [docId] inside [recoveryDir].
     */
    fun discardDraft(
        runtime: AndroidAppRuntime,
        recoveryDir: String,
        docId: String,
    ) {
        val validDir = validateRecoveryDir(recoveryDir)
        val validId = validateDocumentId(docId)
        runtime.discardRecoverableDraft(validDir, validId)
    }
}
