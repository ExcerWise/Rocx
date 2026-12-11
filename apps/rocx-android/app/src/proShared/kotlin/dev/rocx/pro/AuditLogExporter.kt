package dev.rocx.pro

import android.content.Context
import uniffi.rocx_android.AndroidAuditRecord
import uniffi.rocx_android.AndroidAuditSink
import java.io.File
import java.io.FileOutputStream
import java.time.Instant
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit

/**
 * Thread-safe [AndroidAuditSink] persisting compliance events as an append-only
 * SHA-256 hash-chained JSONL log under `filesDir/audit/audit.jsonl`.
 */
class AuditLogExporter(
    private val auditFile: File,
) : AndroidAuditSink {

    constructor(context: Context) : this(defaultAuditFile(context))

    private val lock = Any()
    private var hydrated = false
    private var lastSeq = 0L
    private var lastHash = AuditChainVerifier.GENESIS_HASH

    override fun record(event: AndroidAuditRecord) {
        synchronized(lock) {
            runCatching {
                hydrateChainTailLocked()
                auditFile.parentFile?.mkdirs()

                val nextSeq = lastSeq + 1L
                val timestampUtc = DateTimeFormatter.ISO_INSTANT.format(
                    Instant.now().truncatedTo(ChronoUnit.SECONDS),
                )
                val record = AuditChainVerifier.buildNextRecord(
                    seq = nextSeq,
                    timestampUtc = timestampUtc,
                    kind = event.kind,
                    documentId = event.documentId,
                    detail = event.detail,
                    prevHash = lastHash,
                )
                val lineBytes = (AuditChainVerifier.toJsonLine(record) + "\n").toByteArray(Charsets.UTF_8)
                FileOutputStream(auditFile, true).use { out ->
                    out.write(lineBytes)
                    out.flush()
                }
                lastSeq = nextSeq
                lastHash = record.entryHash
            }
        }
    }

    /**
     * Returns `true` when at least one non-empty audit entry has been persisted.
     */
    fun hasEntries(): Boolean = synchronized(lock) {
        auditFile.exists() && auditFile.length() > 0L
    }

    /**
     * Verifies the full SHA-256 hash chain on disk and detects edits, deletions, or reordering.
     */
    fun verifyChain(): AuditChainCheckResult = synchronized(lock) {
        if (!auditFile.exists()) {
            return@synchronized AuditChainCheckResult(valid = true, entryCount = 0)
        }
        runCatching {
            AuditChainVerifier.verifyJsonlLines(auditFile.readLines(Charsets.UTF_8))
        }.getOrElse { err ->
            AuditChainCheckResult(
                valid = false,
                entryCount = 0,
                failureLine = 1,
                reason = "Failed to read audit log: ${err.message}",
            )
        }
    }

    /**
     * Exports raw UTF-8 JSONL audit log bytes for Storage Access Framework export.
     */
    fun exportJsonlBytes(): ByteArray = synchronized(lock) {
        if (!auditFile.exists()) {
            ByteArray(0)
        } else {
            runCatching { auditFile.readBytes() }.getOrDefault(ByteArray(0))
        }
    }

    private fun hydrateChainTailLocked() {
        if (hydrated) return
        hydrated = true
        if (!auditFile.exists() || auditFile.length() == 0L) {
            lastSeq = 0L
            lastHash = AuditChainVerifier.GENESIS_HASH
            return
        }
        val lines = runCatching { auditFile.readLines(Charsets.UTF_8) }.getOrDefault(emptyList())
        for (line in lines.asReversed()) {
            if (line.isBlank()) continue
            val parsed = AuditChainVerifier.parseJsonLine(line)
            if (parsed != null) {
                lastSeq = parsed.seq
                lastHash = parsed.entryHash
            }
            break
        }
    }

    companion object {
        fun defaultAuditFile(context: Context): File {
            val base = (context.applicationContext ?: context).filesDir
            return File(File(base, "audit"), "audit.jsonl")
        }
    }
}
