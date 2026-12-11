package dev.rocx.proofing

import android.content.Context
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.Data
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.Operation
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import dev.rocx.BuildConfig
import dev.rocx.pro.EditionIntegrationFactory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.rocx_android.AndroidProofPackSpec
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.security.MessageDigest

/**
 * Pure Kotlin URL, path-segment, size-cap, and SHA-256 integrity verification helpers for
 * downloadable Hunspell/MyThes proofing packs.
 */
object PackChecksumVerifier {
    private const val BUFFER_SIZE_BYTES = 8192
    private val SHA256_HEX_REGEX = Regex("^[0-9a-fA-F]{64}$")

    /**
     * Returns `true` only when [url] parses as an `https://` URL with a non-empty host.
     */
    fun isValidHttpsUrl(url: String): Boolean {
        val trimmed = url.trim()
        if (trimmed.isEmpty()) return false
        return runCatching {
            val uri = URI(trimmed)
            uri.scheme?.equals("https", ignoreCase = true) == true &&
                !uri.host.isNullOrBlank()
        }.getOrDefault(false)
    }

    /**
     * Validates and lowercases a 64-character SHA-256 hex digest.
     */
    fun normalizeSha256Hex(sha256Hex: String): String {
        val trimmed = sha256Hex.trim()
        require(SHA256_HEX_REGEX.matches(trimmed)) {
            "Expected 64-character SHA-256 hex string"
        }
        return trimmed.lowercase()
    }

    /**
     * Ensures [segment] is a single safe filename or directory name without traversal sequences.
     */
    fun sanitizePackPathSegment(segment: String): String {
        val trimmed = segment.trim()
        require(trimmed.isNotEmpty()) { "Path segment must not be blank" }
        require(!trimmed.contains('/') && !trimmed.contains('\\')) {
            "Path segment must not contain path separators"
        }
        require(trimmed != "." && trimmed != ".." && !trimmed.contains("..")) {
            "Path segment must not contain traversal tokens"
        }
        require(!trimmed.contains('\u0000')) {
            "Path segment must not contain NUL bytes"
        }
        return trimmed
    }

    /**
     * Computes lowercase SHA-256 hex digest for [bytes].
     */
    fun sha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.toHexLowercase()
    }

    /**
     * Streams [input] into [output] up to [maxBytes], computing SHA-256 on the fly and failing
     * if the stream exceeds [maxBytes] or the final digest differs from [expectedSha256Hex].
     */
    @Throws(IOException::class, IllegalArgumentException::class)
    fun copyBoundedAndVerifySha256(
        input: InputStream,
        output: OutputStream,
        maxBytes: Long,
        expectedSha256Hex: String,
    ): Long {
        require(maxBytes > 0L) { "maxBytes must be positive" }
        val expectedNormalized = normalizeSha256Hex(expectedSha256Hex)
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(BUFFER_SIZE_BYTES)
        var totalBytes = 0L

        while (true) {
            val read = input.read(buffer)
            if (read <= 0) break
            totalBytes += read.toLong()
            if (totalBytes > maxBytes) {
                throw IOException("Download exceeded maxBytes cap ($maxBytes)")
            }
            digest.update(buffer, 0, read)
            output.write(buffer, 0, read)
        }
        output.flush()

        val actualHex = digest.digest().toHexLowercase()
        if (actualHex != expectedNormalized) {
            throw IOException("SHA-256 checksum mismatch: expected $expectedNormalized, got $actualHex")
        }
        return totalBytes
    }

    private fun ByteArray.toHexLowercase(): String = buildString(size * 2) {
        for (b in this@toHexLowercase) {
            val v = b.toInt() and 0xFF
            append(HEX_CHARS[v ushr 4])
            append(HEX_CHARS[v and 0x0F])
        }
    }

    private const val HEX_CHARS = "0123456789abcdef"
}

/**
 * Pure Kotlin policy gate determining whether external proofing pack downloads are blocked
 * by an air-gapped build configuration or active enterprise MDM restrictions.
 */
object PackNetworkPolicy {
    fun networkBlockReason(
        isAirgappedBuild: Boolean,
        policyBlockExternalNetwork: Boolean,
    ): String? = when {
        isAirgappedBuild ->
            "External network access is disabled in Rocx Pro Air-Gapped."
        policyBlockExternalNetwork ->
            "Proofing pack downloads are blocked by enterprise MDM policy (block_external_network)."
        else -> null
    }
}

/**
 * WorkManager [CoroutineWorker] downloading each file in an [AndroidProofPackSpec] over HTTPS
 * with bounded streaming, SHA-256 verification, and atomic placement under `filesDir/proofing/<packId>/`.
 */
class PackDownloaderWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {

    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val policyBlocked = inputData.getBoolean(KEY_BLOCK_EXTERNAL_NETWORK, false) ||
            runCatching { EditionIntegrationFactory.create(applicationContext).isExternalNetworkBlocked() }
                .getOrDefault(false)
        PackNetworkPolicy.networkBlockReason(BuildConfig.IS_AIRGAPPED, policyBlocked)?.let { reason ->
            return@withContext Result.failure(workDataOf(KEY_ERROR to reason))
        }

        val rawPackId = inputData.getString(KEY_PACK_ID)
            ?: return@withContext Result.failure(workDataOf(KEY_ERROR to "Missing pack id"))
        val filenames = inputData.getStringArray(KEY_FILENAMES)
            ?: return@withContext Result.failure(workDataOf(KEY_ERROR to "Missing filenames"))
        val urls = inputData.getStringArray(KEY_URLS)
            ?: return@withContext Result.failure(workDataOf(KEY_ERROR to "Missing URLs"))
        val sha256s = inputData.getStringArray(KEY_SHA256S)
            ?: return@withContext Result.failure(workDataOf(KEY_ERROR to "Missing checksums"))
        val maxBytesArr = inputData.getLongArray(KEY_MAX_BYTES)
            ?: return@withContext Result.failure(workDataOf(KEY_ERROR to "Missing maxBytes"))

        if (filenames.isEmpty() ||
            filenames.size != urls.size ||
            filenames.size != sha256s.size ||
            filenames.size != maxBytesArr.size
        ) {
            return@withContext Result.failure(workDataOf(KEY_ERROR to "Invalid pack file metadata"))
        }

        val packId = runCatching {
            PackChecksumVerifier.sanitizePackPathSegment(rawPackId)
        }.getOrElse { err ->
            return@withContext Result.failure(workDataOf(KEY_ERROR to (err.message ?: "Invalid pack id")))
        }

        val proofingRoot = File(applicationContext.filesDir, "proofing").apply { mkdirs() }
        val stagingDir = File(proofingRoot, ".staging-$packId-$id").apply { mkdirs() }
        val targetDir = File(proofingRoot, packId).apply { mkdirs() }

        try {
            val stagedPairs = mutableListOf<Pair<File, File>>()
            for (idx in filenames.indices) {
                val safeFilename = PackChecksumVerifier.sanitizePackPathSegment(filenames[idx])
                val urlStr = urls[idx].trim()
                if (!PackChecksumVerifier.isValidHttpsUrl(urlStr)) {
                    return@withContext Result.failure(
                        workDataOf(KEY_ERROR to "Non-HTTPS pack URL rejected"),
                    )
                }
                val expectedSha = PackChecksumVerifier.normalizeSha256Hex(sha256s[idx])
                val maxBytes = maxBytesArr[idx]
                if (maxBytes <= 0L) {
                    return@withContext Result.failure(
                        workDataOf(KEY_ERROR to "Non-positive maxBytes for $safeFilename"),
                    )
                }

                val stagedFile = File(stagingDir, "$safeFilename.part")
                downloadAndVerifyFile(
                    urlStr = urlStr,
                    stagedFile = stagedFile,
                    maxBytes = maxBytes,
                    expectedSha256Hex = expectedSha,
                )
                stagedPairs += stagedFile to File(targetDir, safeFilename)
            }

            for ((stagedFile, destFile) in stagedPairs) {
                if (destFile.exists()) {
                    destFile.delete()
                }
                if (!stagedFile.renameTo(destFile)) {
                    stagedFile.copyTo(destFile, overwrite = true)
                    stagedFile.delete()
                }
            }

            Result.success(
                workDataOf(
                    KEY_PACK_ID to packId,
                    KEY_INSTALLED_DIR to targetDir.absolutePath,
                ),
            )
        } catch (err: IllegalArgumentException) {
            Result.failure(workDataOf(KEY_ERROR to (err.message ?: "Invalid pack descriptor")))
        } catch (err: IOException) {
            val msg = err.message ?: "Download failed"
            if (msg.contains("checksum mismatch", ignoreCase = true) ||
                msg.contains("exceeded maxBytes", ignoreCase = true)
            ) {
                Result.failure(workDataOf(KEY_ERROR to msg))
            } else if (runAttemptCount < MAX_RETRY_ATTEMPTS) {
                Result.retry()
            } else {
                Result.failure(workDataOf(KEY_ERROR to msg))
            }
        } finally {
            stagingDir.deleteRecursively()
        }
    }

    @Throws(IOException::class)
    private fun downloadAndVerifyFile(
        urlStr: String,
        stagedFile: File,
        maxBytes: Long,
        expectedSha256Hex: String,
    ) {
        val conn = (URL(urlStr).openConnection() as? HttpURLConnection)
            ?: throw IOException("Unsupported connection type for $urlStr")
        try {
            conn.connectTimeout = CONNECT_TIMEOUT_MS
            conn.readTimeout = READ_TIMEOUT_MS
            conn.instanceFollowRedirects = false
            conn.requestMethod = "GET"
            conn.connect()

            val code = conn.responseCode
            if (code !in 200..299) {
                throw IOException("HTTP $code downloading proofing pack file")
            }
            val contentLen = conn.contentLengthLong
            if (contentLen > maxBytes) {
                throw IOException("Download exceeded maxBytes cap ($contentLen > $maxBytes)")
            }

            conn.inputStream.use { input ->
                FileOutputStream(stagedFile).use { out ->
                    PackChecksumVerifier.copyBoundedAndVerifySha256(
                        input = input,
                        output = out,
                        maxBytes = maxBytes,
                        expectedSha256Hex = expectedSha256Hex,
                    )
                }
            }
        } finally {
            conn.disconnect()
        }
    }

    companion object {
        const val KEY_PACK_ID = "pack_id"
        const val KEY_FILENAMES = "filenames"
        const val KEY_URLS = "urls"
        const val KEY_SHA256S = "sha256s"
        const val KEY_MAX_BYTES = "max_bytes"
        const val KEY_INSTALLED_DIR = "installed_dir"
        const val KEY_ERROR = "error"
        const val KEY_BLOCK_EXTERNAL_NETWORK = "block_external_network"

        private const val CONNECT_TIMEOUT_MS = 15_000
        private const val READ_TIMEOUT_MS = 30_000
        private const val MAX_RETRY_ATTEMPTS = 3

        fun buildInputData(
            pack: AndroidProofPackSpec,
            blockExternalNetwork: Boolean = false,
        ): Data {
            val filenames = Array<String?>(pack.files.size) { pack.files[it].filename }
            val urls = Array<String?>(pack.files.size) { pack.files[it].url }
            val sha256s = Array<String?>(pack.files.size) { pack.files[it].sha256Hex }
            val maxBytes = pack.files.map { it.maxBytes.toLong() }.toLongArray()
            return Data.Builder()
                .putString(KEY_PACK_ID, pack.id)
                .putStringArray(KEY_FILENAMES, filenames)
                .putStringArray(KEY_URLS, urls)
                .putStringArray(KEY_SHA256S, sha256s)
                .putLongArray(KEY_MAX_BYTES, maxBytes)
                .putBoolean(KEY_BLOCK_EXTERNAL_NETWORK, blockExternalNetwork)
                .build()
        }
    }
}

/**
 * Schedules background proofing pack downloads via [WorkManager].
 */
object PackDownloadScheduler {
    fun enqueuePack(
        context: Context,
        pack: AndroidProofPackSpec,
        blockExternalNetwork: Boolean = false,
    ): Operation? {
        val policyBlocked = blockExternalNetwork ||
            runCatching { EditionIntegrationFactory.create(context).isExternalNetworkBlocked() }
                .getOrDefault(false)
        if (PackNetworkPolicy.networkBlockReason(BuildConfig.IS_AIRGAPPED, policyBlocked) != null) {
            return null
        }

        val constraints = Constraints.Builder()
            .setRequiredNetworkType(NetworkType.CONNECTED)
            .build()

        val request = OneTimeWorkRequestBuilder<PackDownloaderWorker>()
            .setConstraints(constraints)
            .setInputData(PackDownloaderWorker.buildInputData(pack, blockExternalNetwork = false))
            .addTag("proofing-pack")
            .build()

        return WorkManager.getInstance(context).enqueueUniqueWork(
            "proofing-pack-${pack.id}",
            ExistingWorkPolicy.KEEP,
            request,
        )
    }
}
