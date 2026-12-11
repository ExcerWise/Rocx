package dev.rocx.io

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import dev.rocx.MainActivity
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream

/**
 * Persisted entry in the Recent Documents list backed by [SharedPreferences].
 */
data class RecentDocumentEntry(
    val uriString: String,
    val displayName: String,
    val formatId: String,
    val lastOpenedEpochMs: Long,
)

/**
 * Resolved metadata for a SAF document URI.
 */
data class SafDocumentMetadata(
    val displayName: String?,
    val mimeType: String?,
    val reportedSizeBytes: Long?,
    val extensionHint: String?,
    val formatId: String?,
)

/**
 * Loaded document byte payload and metadata from SAF.
 */
data class LoadedSafDocument(
    val uri: Uri,
    val bytes: ByteArray,
    val metadata: SafDocumentMetadata,
)

/**
 * Pure Kotlin format inference, MIME mapping, and bounded stream reading helpers for all 13
 * document formats supported by Rocx.
 */
object SafFormatRegistry {
    const val MAX_DOCUMENT_BYTES: Long = 512L * 1024L * 1024L

    val NATIVELY_EDITABLE_FORMATS: Set<String> = setOf(
        "docx",
        "dotx",
        "markdown",
        "odt",
        "fodt",
        "hwpx",
    )

    val SUPPORTED_OPEN_MIME_TYPES: Array<String> = arrayOf(
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "application/msword",
        "application/vnd.oasis.opendocument.text",
        "application/vnd.oasis.opendocument.text-flat-xml",
        "application/hwp+zip",
        "application/vnd.hancom.hwpx",
        "application/rtf",
        "text/rtf",
        "application/wordperfect",
        "application/vnd.wordperfect",
        "text/markdown",
        "text/x-markdown",
        "text/plain",
        "text/html",
        "application/epub+zip",
        "application/pdf",
        "application/octet-stream",
    )

    private val extensionToFormatId: Map<String, String> = mapOf(
        "docx" to "docx",
        "dotx" to "dotx",
        "doc" to "doc",
        "odt" to "odt",
        "fodt" to "fodt",
        "md" to "markdown",
        "markdown" to "markdown",
        "pdf" to "pdf",
        "rtf" to "rtf",
        "txt" to "txt",
        "html" to "html",
        "htm" to "html",
        "epub" to "epub",
        "wpd" to "wpd",
        "hwpx" to "hwpx",
    )

    private val mimeToExtension: Map<String, String> = mapOf(
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" to "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template" to "dotx",
        "application/msword" to "doc",
        "application/vnd.oasis.opendocument.text" to "odt",
        "application/vnd.oasis.opendocument.text-flat-xml" to "fodt",
        "application/hwp+zip" to "hwpx",
        "application/vnd.hancom.hwpx" to "hwpx",
        "application/rtf" to "rtf",
        "text/rtf" to "rtf",
        "application/wordperfect" to "wpd",
        "application/vnd.wordperfect" to "wpd",
        "text/markdown" to "md",
        "text/x-markdown" to "md",
        "text/plain" to "txt",
        "text/html" to "html",
        "application/epub+zip" to "epub",
        "application/pdf" to "pdf",
    )

    private val formatIdToMime: Map<String, String> = mapOf(
        "docx" to "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "dotx" to "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "doc" to "application/msword",
        "odt" to "application/vnd.oasis.opendocument.text",
        "fodt" to "application/vnd.oasis.opendocument.text-flat-xml",
        "markdown" to "text/markdown",
        "md" to "text/markdown",
        "pdf" to "application/pdf",
        "rtf" to "application/rtf",
        "txt" to "text/plain",
        "plain_text" to "text/plain",
        "plaintext" to "text/plain",
        "html" to "text/html",
        "htm" to "text/html",
        "epub" to "application/epub+zip",
        "wpd" to "application/wordperfect",
        "hwpx" to "application/vnd.hancom.hwpx",
    )

    private val formatIdToDefaultExtension: Map<String, String> = mapOf(
        "docx" to "docx",
        "dotx" to "dotx",
        "doc" to "doc",
        "odt" to "odt",
        "fodt" to "fodt",
        "markdown" to "md",
        "md" to "md",
        "pdf" to "pdf",
        "rtf" to "rtf",
        "txt" to "txt",
        "plain_text" to "txt",
        "plaintext" to "txt",
        "html" to "html",
        "htm" to "html",
        "epub" to "epub",
        "wpd" to "wpd",
        "hwpx" to "hwpx",
    )

    /**
     * Infers a normalized lowercase extension (without leading dot) from [displayName] or [mimeType].
     */
    fun inferExtension(displayName: String?, mimeType: String?): String? {
        val fromName = displayName
            ?.trim()
            ?.substringAfterLast('/')
            ?.substringAfterLast('\\')
            ?.let { file ->
                val dot = file.lastIndexOf('.')
                if (dot > 0 && dot < file.lastIndex) {
                    file.substring(dot + 1).lowercase()
                } else {
                    null
                }
            }
        if (fromName != null && extensionToFormatId.containsKey(fromName)) {
            return fromName
        }

        val normalizedMime = mimeType
            ?.substringBefore(';')
            ?.trim()
            ?.lowercase()
        val fromMime = normalizedMime?.let { mimeToExtension[it] }
        return fromMime ?: fromName
    }

    /**
     * Infers the canonical `rocx-io` format identifier from [displayName] or [mimeType].
     */
    fun inferFormatId(displayName: String?, mimeType: String?): String? {
        val ext = inferExtension(displayName, mimeType) ?: return null
        return extensionToFormatId[ext] ?: ext
    }

    fun mimeTypeForFormatId(formatId: String): String {
        val normalized = formatId.trim().removePrefix(".").lowercase()
        return formatIdToMime[normalized] ?: "application/octet-stream"
    }

    fun defaultExtensionForFormatId(formatId: String): String {
        val normalized = formatId.trim().removePrefix(".").lowercase()
        return formatIdToDefaultExtension[normalized] ?: normalized.ifEmpty { "docx" }
    }

    fun isNativelyEditableFormat(formatId: String): Boolean {
        val normalized = formatId.trim().removePrefix(".").lowercase()
        val canonical = extensionToFormatId[normalized] ?: normalized
        return canonical in NATIVELY_EDITABLE_FORMATS
    }

    fun ensureExtension(fileName: String, formatId: String): String {
        val ext = defaultExtensionForFormatId(formatId)
        val trimmed = fileName.trim().ifEmpty { "Untitled" }
        val currentExt = trimmed.substringAfterLast('.', "")
        if (currentExt.equals(ext, ignoreCase = true)) {
            return trimmed
        }
        val stem = if (trimmed.contains('.')) trimmed.substringBeforeLast('.') else trimmed
        return "$stem.$ext"
    }

    /**
     * Reads all bytes from [input] while enforcing a strict [maxBytes] cap (default `512 MiB`).
     */
    fun readBoundedBytes(
        input: InputStream,
        maxBytes: Long = MAX_DOCUMENT_BYTES,
    ): ByteArray {
        require(maxBytes > 0L) { "maxBytes must be positive" }
        val buffer = ByteArray(64 * 1024)
        val out = ByteArrayOutputStream()
        var total = 0L
        while (true) {
            val read = input.read(buffer)
            if (read <= 0) break
            total += read.toLong()
            if (total > maxBytes) {
                throw IOException("Document exceeds maximum allowed size of ${maxBytes / (1024 * 1024)} MiB")
            }
            out.write(buffer, 0, read)
        }
        return out.toByteArray()
    }
}

/**
 * Storage Access Framework (SAF), recent document persistence, and multi-window launcher helpers.
 */
object SafDocumentIO {
    private const val PREFS_NAME = "rocx_recent_documents"
    private const val KEY_RECENT_JSON = "recent_entries_v1"
    private const val MAX_RECENT_ENTRIES = 20

    fun createOpenDocumentIntent(): Intent =
        Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_MIME_TYPES, SafFormatRegistry.SUPPORTED_OPEN_MIME_TYPES)
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION,
            )
        }

    fun createSaveAsDocumentIntent(
        suggestedFileName: String,
        formatId: String,
    ): Intent {
        val targetName = SafFormatRegistry.ensureExtension(suggestedFileName, formatId)
        return Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = SafFormatRegistry.mimeTypeForFormatId(formatId)
            putExtra(Intent.EXTRA_TITLE, targetName)
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION,
            )
        }
    }

    fun takePersistablePermission(
        context: Context,
        uri: Uri,
        allowWrite: Boolean,
    ) {
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or
            if (allowWrite) Intent.FLAG_GRANT_WRITE_URI_PERMISSION else 0
        runCatching {
            context.contentResolver.takePersistableUriPermission(uri, flags)
        }.onFailure {
            if (allowWrite) {
                runCatching {
                    context.contentResolver.takePersistableUriPermission(
                        uri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                }
            }
        }
    }

    fun queryMetadata(context: Context, uri: Uri): SafDocumentMetadata {
        val resolver = context.contentResolver
        val mimeType = runCatching { resolver.getType(uri) }.getOrNull()
        var displayName: String? = null
        var sizeBytes: Long? = null

        runCatching {
            resolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                        displayName = cursor.getString(nameIdx)
                    }
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        sizeBytes = cursor.getLong(sizeIdx)
                    }
                }
            }
        }

        if (displayName.isNullOrBlank()) {
            displayName = uri.lastPathSegment?.substringAfterLast('/')
        }

        val extensionHint = SafFormatRegistry.inferExtension(displayName, mimeType)
        val formatId = SafFormatRegistry.inferFormatId(displayName, mimeType)

        return SafDocumentMetadata(
            displayName = displayName,
            mimeType = mimeType,
            reportedSizeBytes = sizeBytes,
            extensionHint = extensionHint,
            formatId = formatId,
        )
    }

    fun readDocumentBytes(
        context: Context,
        uri: Uri,
        maxBytes: Long = SafFormatRegistry.MAX_DOCUMENT_BYTES,
    ): LoadedSafDocument {
        val metadata = queryMetadata(context, uri)
        val reported = metadata.reportedSizeBytes
        if (reported != null && reported > maxBytes) {
            throw IOException(
                "Document size ($reported bytes) exceeds maximum allowed size (${maxBytes / (1024 * 1024)} MiB)",
            )
        }
        val stream = context.contentResolver.openInputStream(uri)
            ?: throw IOException("Unable to open input stream for $uri")
        val bytes = stream.use { SafFormatRegistry.readBoundedBytes(it, maxBytes) }
        return LoadedSafDocument(uri = uri, bytes = bytes, metadata = metadata)
    }

    fun writeDocumentBytes(
        context: Context,
        uri: Uri,
        bytes: ByteArray,
    ) {
        val stream = context.contentResolver.openOutputStream(uri, "wt")
            ?: throw IOException("Unable to open output stream for $uri")
        stream.use { out ->
            out.write(bytes)
            out.flush()
        }
    }

    fun recordRecentDocument(
        context: Context,
        uri: Uri,
        displayName: String,
        formatId: String,
        nowEpochMs: Long = System.currentTimeMillis(),
    ) {
        val existing = loadRecentDocuments(context).toMutableList()
        val uriStr = uri.toString()
        existing.removeAll { it.uriString == uriStr }
        existing.add(
            0,
            RecentDocumentEntry(
                uriString = uriStr,
                displayName = displayName.ifBlank { "Untitled" },
                formatId = formatId.ifBlank { "docx" },
                lastOpenedEpochMs = nowEpochMs,
            ),
        )
        val trimmed = existing.take(MAX_RECENT_ENTRIES)
        saveRecentList(context, trimmed)
    }

    fun loadRecentDocuments(context: Context): List<RecentDocumentEntry> {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val raw = prefs.getString(KEY_RECENT_JSON, null) ?: return emptyList()
        return runCatching {
            val arr = JSONArray(raw)
            val result = ArrayList<RecentDocumentEntry>(arr.length())
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val uriStr = obj.optString("uri", "")
                if (uriStr.isBlank()) continue
                result += RecentDocumentEntry(
                    uriString = uriStr,
                    displayName = obj.optString("name", "Untitled"),
                    formatId = obj.optString("format", "docx"),
                    lastOpenedEpochMs = obj.optLong("ts", 0L),
                )
            }
            result
        }.getOrDefault(emptyList())
    }

    fun removeRecentDocument(context: Context, uriString: String) {
        val remaining = loadRecentDocuments(context).filterNot { it.uriString == uriString }
        saveRecentList(context, remaining)
    }

    fun clearRecentDocuments(context: Context) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .remove(KEY_RECENT_JSON)
            .apply()
    }

    fun launchNewWindow(activity: Activity, uri: Uri? = null) {
        val intent = Intent(activity, MainActivity::class.java).apply {
            action = if (uri != null) Intent.ACTION_VIEW else Intent.ACTION_MAIN
            if (uri != null) {
                data = uri
                addFlags(
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                )
            } else {
                putExtra(EXTRA_START_BLANK_WINDOW, true)
            }
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_DOCUMENT or
                    Intent.FLAG_ACTIVITY_MULTIPLE_TASK or
                    Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT,
            )
        }
        activity.startActivity(intent)
    }

    const val EXTRA_START_BLANK_WINDOW: String = "dev.rocx.EXTRA_START_BLANK_WINDOW"

    private fun saveRecentList(context: Context, entries: List<RecentDocumentEntry>) {
        val arr = JSONArray()
        entries.forEach { entry ->
            arr.put(
                JSONObject().apply {
                    put("uri", entry.uriString)
                    put("name", entry.displayName)
                    put("format", entry.formatId)
                    put("ts", entry.lastOpenedEpochMs)
                },
            )
        }
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_RECENT_JSON, arr.toString())
            .apply()
    }
}
