package dev.rocx.input

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.core.content.FileProvider
import uniffi.rocx_android.AndroidClipboardData
import uniffi.rocx_android.AndroidDocumentHandle
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream

/**
 * User-selectable paste formatting mode exposed in floating/context menus.
 */
data class PasteModeOption(
    val modeId: String,
    val label: String,
)

/**
 * Pure Kotlin clipboard paste-mode normalization and payload helpers.
 */
object ClipboardModeHelper {
    const val DEFAULT: String = "default"
    const val KEEP_SOURCE: String = "keep_source"
    const val MERGE: String = "merge"
    const val PLAIN_TEXT: String = "plain_text"
    const val MAX_CLIPBOARD_IMAGE_BYTES: Int = 32 * 1024 * 1024

    private val pngSignature = byteArrayOf(
        0x89.toByte(),
        0x50,
        0x4E,
        0x47,
        0x0D,
        0x0A,
        0x1A,
        0x0A,
    )

    /**
     * Normalizes a raw paste mode string or alias to one of Rocx's canonical FFI modes:
     * `"default"`, `"keep_source"`, `"merge"`, or `"plain_text"`.
     */
    fun normalizePasteMode(raw: String?): String {
        val cleaned = raw?.trim()?.lowercase()?.replace('-', '_').orEmpty()
        return when (cleaned) {
            "keep_source", "keepsource", "keepsourceformatting", "keep_source_formatting" -> KEEP_SOURCE
            "merge", "merge_formatting", "mergeformatting" -> MERGE
            "plain_text", "plaintext", "keep_text_only", "keeptextonly", "text_only" -> PLAIN_TEXT
            else -> DEFAULT
        }
    }

    /**
     * Returns available paste mode options tailored to the clipboard payload contents.
     */
    fun availablePasteModes(hasHtml: Boolean, hasImage: Boolean): List<PasteModeOption> {
        if (hasImage && !hasHtml) {
            return listOf(
                PasteModeOption(DEFAULT, "Paste Image"),
            )
        }
        return if (hasHtml) {
            listOf(
                PasteModeOption(KEEP_SOURCE, "Keep Source Formatting"),
                PasteModeOption(MERGE, "Merge Formatting"),
                PasteModeOption(PLAIN_TEXT, "Keep Text Only"),
            )
        } else {
            listOf(
                PasteModeOption(DEFAULT, "Paste"),
                PasteModeOption(PLAIN_TEXT, "Keep Text Only"),
            )
        }
    }

    /**
     * Returns true when [data] contains at least one non-empty clipboard representation.
     */
    fun hasPasteableContent(data: AndroidClipboardData?): Boolean {
        if (data == null) return false
        return data.plainText.isNotEmpty() ||
            !data.html.isNullOrEmpty() ||
            (data.imagePng != null && data.imagePng!!.isNotEmpty())
    }

    /**
     * Constructs a normalized [AndroidClipboardData] instance from optional fields.
     */
    fun buildClipboardData(
        plainText: String? = null,
        html: String? = null,
        imagePng: ByteArray? = null,
    ): AndroidClipboardData = AndroidClipboardData(
        plainText = plainText.orEmpty(),
        html = html?.takeIf { it.isNotEmpty() },
        imagePng = imagePng?.takeIf { it.isNotEmpty() },
    )

    /**
     * Returns true when [bytes] starts with the 8-byte PNG signature.
     */
    fun isPngHeader(bytes: ByteArray): Boolean {
        if (bytes.size < pngSignature.size) return false
        for (i in pngSignature.indices) {
            if (bytes[i] != pngSignature[i]) return false
        }
        return true
    }

    /**
     * Reads at most [maxBytes] from [input] into a byte array, returning `null` if empty or
     * if the stream exceeds [maxBytes].
     */
    fun readBoundedBytesOrNull(
        input: InputStream,
        maxBytes: Int = MAX_CLIPBOARD_IMAGE_BYTES,
    ): ByteArray? {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(16 * 1024)
        var total = 0
        while (true) {
            val read = input.read(buf)
            if (read <= 0) break
            total += read
            if (total > maxBytes) {
                return null
            }
            out.write(buf, 0, read)
        }
        val result = out.toByteArray()
        return result.takeIf { it.isNotEmpty() }
    }
}

/**
 * Bridges Android's system [ClipboardManager] (plain text, HTML, and `content://` images)
 * with [AndroidDocumentHandle]'s copy/cut/paste FFI methods.
 */
class AndroidClipboardBridge(
    private val context: Context,
) {
    private val clipboardManager: ClipboardManager?
        get() = context.getSystemService(ClipboardManager::class.java)

    private var lastCopiedImagePng: ByteArray? = null
    private var lastCopiedImageTimestampMs: Long = 0L

    /**
     * Copies the active document selection and writes it to the system clipboard.
     */
    fun copySelection(doc: AndroidDocumentHandle): AndroidClipboardData? {
        val data = runCatching { doc.copySelectionClipboard() }.getOrNull() ?: return null
        writeToSystemClipboard(data)
        return data
    }

    /**
     * Cuts the active document selection and writes it to the system clipboard.
     */
    fun cutSelection(doc: AndroidDocumentHandle): AndroidClipboardData? {
        val data = runCatching { doc.cutSelectionClipboard() }.getOrNull() ?: return null
        writeToSystemClipboard(data)
        return data
    }

    /**
     * Reads the current system clipboard and pastes it into [doc] using [pasteMode].
     * Returns `true` when pasteable content was found and applied.
     */
    fun pasteFromClipboard(
        doc: AndroidDocumentHandle,
        pasteMode: String = ClipboardModeHelper.DEFAULT,
    ): Boolean {
        val data = readFromSystemClipboard() ?: return false
        if (!ClipboardModeHelper.hasPasteableContent(data)) {
            return false
        }
        val normalizedMode = ClipboardModeHelper.normalizePasteMode(pasteMode)
        return runCatching {
            doc.pasteClipboard(data, normalizedMode)
            true
        }.getOrDefault(false)
    }

    /**
     * Publishes [data] to Android's [ClipboardManager] using HTML, plain text, or a
     * `FileProvider`-backed image URI when configured.
     */
    fun writeToSystemClipboard(data: AndroidClipboardData) {
        val cm = clipboardManager ?: return
        val imageBytes = data.imagePng?.takeIf { it.isNotEmpty() }
        if (imageBytes != null) {
            lastCopiedImagePng = imageBytes
            lastCopiedImageTimestampMs = System.currentTimeMillis()
            val imageUri = tryCreateShareableImageUri(imageBytes)
            if (imageUri != null) {
                val clip = ClipData.newUri(context.contentResolver, ROCX_IMAGE_CLIP_LABEL, imageUri)
                cm.setPrimaryClip(clip)
                return
            }
            val fallbackClip = if (!data.html.isNullOrEmpty()) {
                ClipData.newHtmlText(ROCX_IMAGE_CLIP_LABEL, data.plainText, data.html)
            } else {
                ClipData.newPlainText(ROCX_IMAGE_CLIP_LABEL, data.plainText)
            }
            cm.setPrimaryClip(fallbackClip)
            return
        }

        lastCopiedImagePng = null
        val clip = if (!data.html.isNullOrEmpty()) {
            ClipData.newHtmlText(ROCX_TEXT_CLIP_LABEL, data.plainText, data.html)
        } else {
            ClipData.newPlainText(ROCX_TEXT_CLIP_LABEL, data.plainText)
        }
        cm.setPrimaryClip(clip)
    }

    /**
     * Reads the active primary clip from Android's [ClipboardManager] into [AndroidClipboardData].
     */
    fun readFromSystemClipboard(): AndroidClipboardData? {
        val cm = clipboardManager ?: return null
        val clip = cm.primaryClip ?: return null
        if (clip.itemCount <= 0) return null

        val item = clip.getItemAt(0) ?: return null
        val description = clip.description
        val uri = item.uri
        val imagePng = if (uri != null && isImageClip(description, uri)) {
            readImageAsPngBytes(uri)
        } else if (description?.label?.toString() == ROCX_IMAGE_CLIP_LABEL) {
            val cached = lastCopiedImagePng
            val clipTimestamp = description.timestamp
            if (cached != null && (clipTimestamp == 0L || clipTimestamp >= lastCopiedImageTimestampMs - 5_000L)) {
                cached
            } else {
                null
            }
        } else {
            null
        }

        val html = item.htmlText?.takeIf { it.isNotEmpty() }
        val rawPlainText = item.text?.toString()
        val plainText = when {
            rawPlainText != null -> rawPlainText
            imagePng != null -> ""
            else -> item.coerceToText(context)?.toString().orEmpty()
        }

        val data = ClipboardModeHelper.buildClipboardData(
            plainText = plainText,
            html = html,
            imagePng = imagePng,
        )
        return data.takeIf { ClipboardModeHelper.hasPasteableContent(it) }
    }

    private fun isImageClip(description: ClipDescription?, uri: Uri): Boolean {
        val mimeFromResolver = runCatching { context.contentResolver.getType(uri) }.getOrNull()
        if (mimeFromResolver?.startsWith("image/") == true) {
            return true
        }
        if (description != null) {
            for (idx in 0 until description.mimeTypeCount) {
                if (description.getMimeType(idx).startsWith("image/")) {
                    return true
                }
            }
        }
        return false
    }

    private fun readImageAsPngBytes(uri: Uri): ByteArray? {
        val raw = runCatching {
            context.contentResolver.openInputStream(uri)?.use { stream ->
                ClipboardModeHelper.readBoundedBytesOrNull(stream)
            }
        }.getOrNull() ?: return null

        if (ClipboardModeHelper.isPngHeader(raw)) {
            return raw
        }
        val bitmap = BitmapFactory.decodeByteArray(raw, 0, raw.size) ?: return null
        return try {
            val encoded = ByteArrayOutputStream()
            if (bitmap.compress(Bitmap.CompressFormat.PNG, 100, encoded)) {
                encoded.toByteArray().takeIf { it.isNotEmpty() }
            } else {
                null
            }
        } finally {
            bitmap.recycle()
        }
    }

    private fun tryCreateShareableImageUri(pngBytes: ByteArray): Uri? {
        val authority = "${context.packageName}.fileprovider"
        if (context.packageManager.resolveContentProvider(authority, 0) == null) {
            return null
        }
        return runCatching {
            val dir = File(context.cacheDir, "clipboard").apply { mkdirs() }
            val file = File(dir, "rocx-clip.png")
            file.writeBytes(pngBytes)
            FileProvider.getUriForFile(context, authority, file)
        }.getOrNull()
    }

    private companion object {
        private const val ROCX_TEXT_CLIP_LABEL = "Rocx Text"
        private const val ROCX_IMAGE_CLIP_LABEL = "Rocx Image"
    }
}
