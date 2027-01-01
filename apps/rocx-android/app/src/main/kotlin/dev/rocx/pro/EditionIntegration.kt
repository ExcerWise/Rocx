package dev.rocx.pro

import android.os.Bundle
import androidx.compose.runtime.Composable
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidAuditSink
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidPolicyConfig
import java.io.ByteArrayInputStream
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.Signature
import java.security.cert.Certificate
import java.security.cert.X509Certificate
import java.util.Base64

/**
 * Result of verifying a SHA-256 hash-chained JSONL enterprise audit log.
 */
data class AuditChainCheckResult(
    val valid: Boolean,
    val entryCount: Int,
    val failureLine: Int? = null,
    val reason: String? = null,
)

/**
 * Single parsed record from the tamper-evident SHA-256 hash-chained JSONL audit log.
 */
data class AuditChainRecord(
    val seq: Long,
    val timestampUtc: String,
    val kind: String,
    val documentId: String,
    val detail: String,
    val prevHash: String,
    val entryHash: String,
)

/**
 * Flavor-polymorphic integration contract between the shared tablet workspace and
 * edition-specific enterprise capabilities (`community` no-op vs `proShared` MDM/Audit/Signing).
 */
interface EditionIntegration {
    fun auditSink(): AndroidAuditSink?

    fun startMdmObservation(onPolicyChanged: (AndroidPolicyConfig) -> Unit)

    fun stopMdmObservation()

    fun currentPolicy(): AndroidPolicyConfig

    fun isExternalNetworkBlocked(): Boolean

    fun canExportAuditLog(): Boolean

    fun exportAuditLogJsonl(): ByteArray

    fun verifyAuditChain(): AuditChainCheckResult

    fun hasEditionActions(): Boolean

    fun openActionsSheet(initialActionId: String? = null)

    fun onBadgeClicked(actionId: String?)

    @Composable
    fun RenderActionsSheet(
        runtime: AndroidAppRuntime?,
        doc: AndroidDocumentHandle?,
        onDocumentReloaded: () -> Unit,
        onShowMessage: (String) -> Unit,
    )
}

/**
 * Pure Kotlin parser mapping Android Enterprise Managed Configurations (`RestrictionsManager`)
 * keys and raw values into [AndroidPolicyConfig].
 */
object MdmRestrictionsParser {
    const val KEY_DISABLED_COMMANDS = "disabled_commands"
    const val KEY_DISABLED_EXPORT_FORMATS = "disabled_export_formats"
    const val KEY_BLOCK_EXTERNAL_NETWORK = "block_external_network"
    const val KEY_LOCKED_WATERMARK = "locked_watermark"
    const val KEY_MANDATORY_TEMPLATE_URI = "mandatory_template_uri"
    const val KEY_REQUIRE_AUDIT_LOGGING = "require_audit_logging"
    const val KEY_LOCK_MANAGED_COMPLIANCE_PACKS = "lock_managed_compliance_packs"
    const val KEY_BLOCK_USER_COMPLIANCE_PACKS = "block_user_compliance_packs"
    const val KEY_MANAGED_COMPLIANCE_PACK_URIS = "managed_compliance_pack_uris"

    fun defaultPolicy(forceAirgapped: Boolean = false): AndroidPolicyConfig = AndroidPolicyConfig(
        disabledCommands = emptyList(),
        disabledExportFormats = emptyList(),
        blockExternalNetwork = forceAirgapped,
        lockedWatermark = null,
        mandatoryTemplatePath = null,
        requireAuditLogging = false,
        lockManagedCompliancePacks = false,
        blockUserCompliancePacks = false,
        managedCompliancePackPaths = emptyList(),
    )

    fun parseFromBundle(
        bundle: Bundle?,
        forceAirgapped: Boolean = false,
        resolveTemplateUri: ((String) -> String?)? = null,
        resolveCompliancePackUri: ((String) -> String?)? = null,
    ): AndroidPolicyConfig {
        if (bundle == null || bundle.isEmpty) {
            return defaultPolicy(forceAirgapped = forceAirgapped)
        }
        val map = LinkedHashMap<String, Any?>(9)
        @Suppress("DEPRECATION")
        for (key in bundle.keySet()) {
            map[key] = bundle.get(key)
        }
        val parsed = parseFromMap(map, forceAirgapped = forceAirgapped)
        val rawTemplate = parsed.mandatoryTemplatePath
        val resolvedTemplate = if (rawTemplate != null && resolveTemplateUri != null) {
            resolveTemplateUri(rawTemplate)?.takeIf { it.isNotBlank() } ?: rawTemplate
        } else {
            rawTemplate
        }
        val resolvedCompliancePaths = if (resolveCompliancePackUri != null) {
            parsed.managedCompliancePackPaths.mapNotNull { rawUri ->
                resolveCompliancePackUri(rawUri)?.takeIf { it.isNotBlank() }
            }
        } else {
            parsed.managedCompliancePackPaths
        }
        return parsed.copy(
            mandatoryTemplatePath = resolvedTemplate,
            managedCompliancePackPaths = resolvedCompliancePaths,
        )
    }

    fun parseFromMap(
        values: Map<String, Any?>,
        forceAirgapped: Boolean = false,
    ): AndroidPolicyConfig {
        val disabledCommands = parseStringList(values[KEY_DISABLED_COMMANDS], lowercase = false)
        val disabledExports = parseStringList(values[KEY_DISABLED_EXPORT_FORMATS], lowercase = true)
        val blockNetwork = forceAirgapped || parseBoolean(values[KEY_BLOCK_EXTERNAL_NETWORK])
        val lockedWatermark = parseOptionalNonBlank(values[KEY_LOCKED_WATERMARK])
        val mandatoryTemplate = parseOptionalNonBlank(values[KEY_MANDATORY_TEMPLATE_URI])
        val requireAudit = parseBoolean(values[KEY_REQUIRE_AUDIT_LOGGING])
        val lockManagedCompliance = parseBoolean(values[KEY_LOCK_MANAGED_COMPLIANCE_PACKS])
        val blockUserCompliance = parseBoolean(values[KEY_BLOCK_USER_COMPLIANCE_PACKS])
        val managedCompliancePaths = parseStringList(values[KEY_MANAGED_COMPLIANCE_PACK_URIS], lowercase = false)

        return AndroidPolicyConfig(
            disabledCommands = disabledCommands,
            disabledExportFormats = disabledExports,
            blockExternalNetwork = blockNetwork,
            lockedWatermark = lockedWatermark,
            mandatoryTemplatePath = mandatoryTemplate,
            requireAuditLogging = requireAudit,
            lockManagedCompliancePacks = lockManagedCompliance,
            blockUserCompliancePacks = blockUserCompliance,
            managedCompliancePackPaths = managedCompliancePaths,
        )
    }

    fun parseStringList(raw: Any?, lowercase: Boolean = false): List<String> {
        val rawItems: List<String> = when (raw) {
            null -> emptyList()
            is Array<*> -> raw.mapNotNull { it?.toString() }
            is Iterable<*> -> raw.mapNotNull { it?.toString() }
            is String -> parseEncodedStringList(raw)
            else -> emptyList()
        }
        if (rawItems.isEmpty()) return emptyList()
        val deduped = LinkedHashSet<String>(rawItems.size)
        for (item in rawItems) {
            val trimmed = item.trim()
            if (trimmed.isNotEmpty()) {
                deduped.add(if (lowercase) trimmed.lowercase() else trimmed)
            }
        }
        return deduped.toList()
    }

    fun parseBoolean(raw: Any?): Boolean = when (raw) {
        is Boolean -> raw
        is Number -> raw.toInt() != 0
        is String -> raw.trim().equals("true", ignoreCase = true) || raw.trim() == "1"
        else -> false
    }

    fun parseOptionalNonBlank(raw: Any?): String? =
        raw?.toString()?.trim()?.takeIf { it.isNotEmpty() }

    private fun parseEncodedStringList(raw: String): List<String> {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return emptyList()
        if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
            parseJsonStringArray(trimmed)?.let { return it }
        }
        return trimmed.split(',', ';', '\n')
    }

    private fun parseJsonStringArray(json: String): List<String>? {
        val out = mutableListOf<String>()
        var i = 1
        val end = json.length - 1
        while (i < end) {
            while (i < end && (json[i].isWhitespace() || json[i] == ',')) i++
            if (i >= end) break
            if (json[i] != '"') return null
            val parsed = PureJsonCodec.readString(json, i) ?: return null
            out.add(parsed.first)
            i = parsed.second
        }
        return out
    }
}

/**
 * Pure Kotlin SHA-256 hash-chained JSONL audit log builder and verifier.
 */
object AuditChainVerifier {
    const val GENESIS_HASH: String =
        "0000000000000000000000000000000000000000000000000000000000000000"

    private const val HEX_CHARS = "0123456789abcdef"

    fun computeEntryHash(
        seq: Long,
        timestampUtc: String,
        kind: String,
        documentId: String,
        detail: String,
        prevHash: String,
    ): String {
        val canonical = buildString {
            append(seq)
            append('\u0000')
            append(timestampUtc)
            append('\u0000')
            append(kind)
            append('\u0000')
            append(documentId)
            append('\u0000')
            append(detail)
            append('\u0000')
            append(prevHash)
        }
        val digest = MessageDigest.getInstance("SHA-256").digest(canonical.toByteArray(Charsets.UTF_8))
        return digest.toHexLower()
    }

    fun buildNextRecord(
        seq: Long,
        timestampUtc: String,
        kind: String,
        documentId: String,
        detail: String,
        prevHash: String,
    ): AuditChainRecord {
        val hash = computeEntryHash(
            seq = seq,
            timestampUtc = timestampUtc,
            kind = kind,
            documentId = documentId,
            detail = detail,
            prevHash = prevHash,
        )
        return AuditChainRecord(
            seq = seq,
            timestampUtc = timestampUtc,
            kind = kind,
            documentId = documentId,
            detail = detail,
            prevHash = prevHash,
            entryHash = hash,
        )
    }

    fun toJsonLine(record: AuditChainRecord): String = buildString {
        append('{')
        append("\"seq\":").append(record.seq)
        append(",\"timestamp_utc\":").append(PureJsonCodec.escapeString(record.timestampUtc))
        append(",\"kind\":").append(PureJsonCodec.escapeString(record.kind))
        append(",\"document_id\":").append(PureJsonCodec.escapeString(record.documentId))
        append(",\"detail\":").append(PureJsonCodec.escapeString(record.detail))
        append(",\"prev_hash\":").append(PureJsonCodec.escapeString(record.prevHash))
        append(",\"entry_hash\":").append(PureJsonCodec.escapeString(record.entryHash))
        append('}')
    }

    fun parseJsonLine(line: String): AuditChainRecord? {
        val fields = PureJsonCodec.parseFlatObject(line) ?: return null
        val seq = (fields["seq"] as? Number)?.toLong() ?: return null
        val timestampUtc = fields["timestamp_utc"] as? String ?: return null
        val kind = fields["kind"] as? String ?: return null
        val documentId = fields["document_id"] as? String ?: return null
        val detail = fields["detail"] as? String ?: return null
        val prevHash = fields["prev_hash"] as? String ?: return null
        val entryHash = fields["entry_hash"] as? String ?: return null
        return AuditChainRecord(
            seq = seq,
            timestampUtc = timestampUtc,
            kind = kind,
            documentId = documentId,
            detail = detail,
            prevHash = prevHash,
            entryHash = entryHash,
        )
    }

    fun verifyJsonlText(jsonlText: String): AuditChainCheckResult =
        verifyJsonlLines(jsonlText.lineSequence().toList())

    fun verifyJsonlLines(lines: List<String>): AuditChainCheckResult {
        var expectedSeq = 1L
        var expectedPrevHash = GENESIS_HASH
        var entryCount = 0

        lines.forEachIndexed { idx, rawLine ->
            val lineNum = idx + 1
            if (rawLine.isBlank()) return@forEachIndexed

            val record = parseJsonLine(rawLine)
                ?: return AuditChainCheckResult(
                    valid = false,
                    entryCount = entryCount,
                    failureLine = lineNum,
                    reason = "Malformed JSONL audit record at line $lineNum",
                )

            if (record.seq != expectedSeq) {
                return AuditChainCheckResult(
                    valid = false,
                    entryCount = entryCount,
                    failureLine = lineNum,
                    reason = "Sequence mismatch at line $lineNum: expected $expectedSeq, found ${record.seq}",
                )
            }

            if (!record.prevHash.equals(expectedPrevHash, ignoreCase = false)) {
                return AuditChainCheckResult(
                    valid = false,
                    entryCount = entryCount,
                    failureLine = lineNum,
                    reason = "Chain link mismatch at line $lineNum",
                )
            }

            val recomputed = computeEntryHash(
                seq = record.seq,
                timestampUtc = record.timestampUtc,
                kind = record.kind,
                documentId = record.documentId,
                detail = record.detail,
                prevHash = record.prevHash,
            )
            if (!record.entryHash.equals(recomputed, ignoreCase = false)) {
                return AuditChainCheckResult(
                    valid = false,
                    entryCount = entryCount,
                    failureLine = lineNum,
                    reason = "SHA-256 digest mismatch at line $lineNum (tampered entry)",
                )
            }

            expectedPrevHash = record.entryHash
            expectedSeq += 1L
            entryCount += 1
        }

        return AuditChainCheckResult(
            valid = true,
            entryCount = entryCount,
        )
    }

    internal fun ByteArray.toHexLower(): String = buildString(size * 2) {
        for (b in this@toHexLower) {
            val v = b.toInt() and 0xFF
            append(HEX_CHARS[v ushr 4])
            append(HEX_CHARS[v and 0x0F])
        }
    }
}

/**
 * Inspected credential metadata extracted from a validated PKCS#12 (`.p12`/`.pfx`) archive.
 */
data class Pkcs12BundleSummary(
    val alias: String,
    val subjectDn: String,
    val commonName: String,
    val issuerDn: String,
    val certificatePem: String,
    val serialHex: String,
    val keyAlgorithm: String,
)

/**
 * Cryptographic X.509 signature output produced by hardware KeyChain or PKCS#12 signing.
 */
data class X509SignResult(
    val algorithm: String,
    val signatureBytes: ByteArray,
    val signatureBase64: String,
    val payloadSha256Hex: String,
)

/**
 * Pure JCA/JDK helpers for validating PKCS#12 bundles, formatting PEM certificates,
 * and signing/verifying payloads with RSA or ECDSA keys.
 */
object Pkcs12ValidationHelper {
    const val MAX_PKCS12_BYTES: Int = 4 * 1024 * 1024

    fun validateAndInspectPkcs12(
        bytes: ByteArray,
        password: CharArray = CharArray(0),
    ): Result<Pkcs12BundleSummary> = runCatching {
        val (keyStore, alias) = openPkcs12KeyEntry(bytes, password)
        val cert = keyStore.getCertificate(alias) as? X509Certificate
            ?: throw IllegalArgumentException("PKCS#12 entry '$alias' does not contain an X.509 certificate")
        val subjectDn = cert.subjectX500Principal.name
        val issuerDn = cert.issuerX500Principal.name
        Pkcs12BundleSummary(
            alias = alias,
            subjectDn = subjectDn,
            commonName = extractCommonName(subjectDn),
            issuerDn = issuerDn,
            certificatePem = certificateToPem(cert),
            serialHex = cert.serialNumber.toString(16),
            keyAlgorithm = cert.publicKey.algorithm,
        )
    }

    fun signWithPkcs12(
        bytes: ByteArray,
        password: CharArray,
        payload: ByteArray,
        digestAlgorithm: String = "sha256",
    ): Result<X509SignResult> = runCatching {
        val (keyStore, alias) = openPkcs12KeyEntry(bytes, password)
        val privateKey = keyStore.getKey(alias, password) as? PrivateKey
            ?: throw IllegalArgumentException("PKCS#12 entry '$alias' does not contain a private key")
        signBytes(privateKey = privateKey, payload = payload, digestAlgorithm = digestAlgorithm)
    }

    fun signBytes(
        privateKey: PrivateKey,
        payload: ByteArray,
        digestAlgorithm: String = "sha256",
    ): X509SignResult {
        val jcaAlgorithm = resolveSignatureAlgorithm(privateKey.algorithm, digestAlgorithm)
        val signature = Signature.getInstance(jcaAlgorithm)
        signature.initSign(privateKey)
        signature.update(payload)
        val sigBytes = signature.sign()
        val digestHex = with(AuditChainVerifier) {
            MessageDigest.getInstance("SHA-256").digest(payload).toHexLower()
        }
        return X509SignResult(
            algorithm = jcaAlgorithm,
            signatureBytes = sigBytes,
            signatureBase64 = Base64.getEncoder().encodeToString(sigBytes),
            payloadSha256Hex = digestHex,
        )
    }

    fun verifySignature(
        cert: Certificate,
        payload: ByteArray,
        signatureBytes: ByteArray,
        digestAlgorithm: String = "sha256",
    ): Boolean {
        val jcaAlgorithm = resolveSignatureAlgorithm(cert.publicKey.algorithm, digestAlgorithm)
        val signature = Signature.getInstance(jcaAlgorithm)
        signature.initVerify(cert)
        signature.update(payload)
        return signature.verify(signatureBytes)
    }

    fun resolveSignatureAlgorithm(
        keyAlgorithm: String,
        digestAlgorithm: String,
    ): String {
        val digestPrefix = when (digestAlgorithm.trim().lowercase()) {
            "sha256", "sha-256" -> "SHA256"
            "sha384", "sha-384" -> "SHA384"
            "sha512", "sha-512" -> "SHA512"
            else -> throw IllegalArgumentException("Unsupported digest algorithm: $digestAlgorithm")
        }
        return when (keyAlgorithm.trim().uppercase()) {
            "RSA" -> "${digestPrefix}withRSA"
            "EC", "ECDSA" -> "${digestPrefix}withECDSA"
            else -> throw IllegalArgumentException("Unsupported X.509 key algorithm: $keyAlgorithm")
        }
    }

    fun extractCommonName(subjectDn: String): String {
        val parts = splitDnComponents(subjectDn)
        for (part in parts) {
            val trimmed = part.trim()
            if (trimmed.startsWith("CN=", ignoreCase = true)) {
                return trimmed.substring(3).trim().replace("\\,", ",")
            }
        }
        return subjectDn.trim()
    }

    fun certificateToPem(cert: Certificate): String {
        val encoded = Base64.getMimeEncoder(64, "\n".toByteArray(Charsets.US_ASCII))
            .encodeToString(cert.encoded)
        return "-----BEGIN CERTIFICATE-----\n$encoded\n-----END CERTIFICATE-----"
    }

    private fun openPkcs12KeyEntry(
        bytes: ByteArray,
        password: CharArray,
    ): Pair<KeyStore, String> {
        require(bytes.isNotEmpty()) { "PKCS#12 bundle must not be empty" }
        require(bytes.size <= MAX_PKCS12_BYTES) { "PKCS#12 bundle exceeds $MAX_PKCS12_BYTES byte limit" }

        val keyStore = KeyStore.getInstance("PKCS12")
        ByteArrayInputStream(bytes).use { stream ->
            keyStore.load(stream, password)
        }
        val aliases = keyStore.aliases()
        while (aliases.hasMoreElements()) {
            val alias = aliases.nextElement()
            if (keyStore.isKeyEntry(alias)) {
                return keyStore to alias
            }
        }
        throw IllegalArgumentException("PKCS#12 archive contains no private key entry")
    }

    private fun splitDnComponents(dn: String): List<String> {
        val out = mutableListOf<String>()
        val current = StringBuilder()
        var escaped = false
        for (ch in dn) {
            if (escaped) {
                current.append(ch)
                escaped = false
            } else if (ch == '\\') {
                current.append(ch)
                escaped = true
            } else if (ch == ',') {
                out.add(current.toString())
                current.setLength(0)
            } else {
                current.append(ch)
            }
        }
        if (current.isNotEmpty()) {
            out.add(current.toString())
        }
        return out
    }
}

/**
 * Self-contained pure Kotlin JSON reader/escaper used by [AuditChainVerifier] and
 * [MdmRestrictionsParser] so JVM unit tests run without Android `org.json` stubs.
 */
internal object PureJsonCodec {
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

    fun readString(input: String, startQuoteIdx: Int): Pair<String, Int>? {
        if (startQuoteIdx >= input.length || input[startQuoteIdx] != '"') return null
        val sb = StringBuilder()
        var i = startQuoteIdx + 1
        while (i < input.length) {
            val ch = input[i++]
            when (ch) {
                '"' -> return sb.toString() to i
                '\\' -> {
                    if (i >= input.length) return null
                    when (val esc = input[i++]) {
                        '"', '\\', '/' -> sb.append(esc)
                        'b' -> sb.append('\b')
                        'f' -> sb.append('\u000C')
                        'n' -> sb.append('\n')
                        'r' -> sb.append('\r')
                        't' -> sb.append('\t')
                        'u' -> {
                            if (i + 4 > input.length) return null
                            val hex = input.substring(i, i + 4)
                            val code = hex.toIntOrNull(16) ?: return null
                            sb.append(code.toChar())
                            i += 4
                        }
                        else -> return null
                    }
                }
                else -> {
                    if (ch.code < 0x20) return null
                    sb.append(ch)
                }
            }
        }
        return null
    }

    fun parseFlatObject(json: String): Map<String, Any?>? {
        val len = json.length
        var i = skipWs(json, 0)
        if (i >= len || json[i] != '{') return null
        i = skipWs(json, i + 1)
        val result = LinkedHashMap<String, Any?>()
        if (i < len && json[i] == '}') {
            return if (skipWs(json, i + 1) == len) result else null
        }

        while (i < len) {
            val (key, afterKey) = readString(json, i) ?: return null
            i = skipWs(json, afterKey)
            if (i >= len || json[i] != ':') return null
            i = skipWs(json, i + 1)
            if (i >= len) return null

            val valueAndNext: Pair<Any?, Int> = when (json[i]) {
                '"' -> readString(json, i) ?: return null
                't' -> if (json.startsWith("true", i)) (true to i + 4) else return null
                'f' -> if (json.startsWith("false", i)) (false to i + 5) else return null
                'n' -> if (json.startsWith("null", i)) (null to i + 4) else return null
                '-', in '0'..'9' -> readLong(json, i) ?: return null
                else -> return null
            }
            result[key] = valueAndNext.first
            i = skipWs(json, valueAndNext.second)
            if (i >= len) return null
            when (json[i]) {
                ',' -> i = skipWs(json, i + 1)
                '}' -> return if (skipWs(json, i + 1) == len) result else null
                else -> return null
            }
        }
        return null
    }

    private fun readLong(input: String, startIdx: Int): Pair<Long, Int>? {
        var i = startIdx
        if (input[i] == '-') i++
        val digitsStart = i
        while (i < input.length && input[i].isDigit()) i++
        if (i == digitsStart) return null
        val parsed = input.substring(startIdx, i).toLongOrNull() ?: return null
        return parsed to i
    }

    private fun skipWs(input: String, idx: Int): Int {
        var i = idx
        while (i < input.length && input[i].isWhitespace()) i++
        return i
    }
}
