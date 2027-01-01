package dev.rocx.pro

import dev.rocx.proofing.PackNetworkPolicy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.math.BigInteger
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import java.util.Date

class ProEnterprisePureTest {

    @Test
    fun mdmRestrictionsParserParsesListsBooleansAndAirgappedOverride() {
        val defaults = MdmRestrictionsParser.parseFromMap(emptyMap(), forceAirgapped = false)
        assertTrue(defaults.disabledCommands.isEmpty())
        assertTrue(defaults.disabledExportFormats.isEmpty())
        assertFalse(defaults.blockExternalNetwork)
        assertNull(defaults.lockedWatermark)
        assertNull(defaults.mandatoryTemplatePath)
        assertFalse(defaults.requireAuditLogging)
        assertFalse(defaults.lockManagedCompliancePacks)
        assertFalse(defaults.blockUserCompliancePacks)
        assertTrue(defaults.managedCompliancePackPaths.isEmpty())

        val airgappedDefaults = MdmRestrictionsParser.parseFromMap(
            mapOf(MdmRestrictionsParser.KEY_BLOCK_EXTERNAL_NETWORK to false),
            forceAirgapped = true,
        )
        assertTrue(airgappedDefaults.blockExternalNetwork)

        val populated = MdmRestrictionsParser.parseFromMap(
            mapOf(
                MdmRestrictionsParser.KEY_DISABLED_COMMANDS to arrayOf(" file.exportPdf ", "review.redact", "file.exportPdf", " "),
                MdmRestrictionsParser.KEY_DISABLED_EXPORT_FORMATS to "[\"HTML\", \"epub\", \"MD\", \"html\"]",
                MdmRestrictionsParser.KEY_BLOCK_EXTERNAL_NETWORK to "true",
                MdmRestrictionsParser.KEY_LOCKED_WATERMARK to "  CONFIDENTIAL  ",
                MdmRestrictionsParser.KEY_MANDATORY_TEMPLATE_URI to "content://mdm.example/Normal.dotx",
                MdmRestrictionsParser.KEY_REQUIRE_AUDIT_LOGGING to true,
                MdmRestrictionsParser.KEY_LOCK_MANAGED_COMPLIANCE_PACKS to "true",
                MdmRestrictionsParser.KEY_BLOCK_USER_COMPLIANCE_PACKS to true,
                MdmRestrictionsParser.KEY_MANAGED_COMPLIANCE_PACK_URIS to "content://mdm.example/a.json, /data/b.json",
            ),
            forceAirgapped = false,
        )
        assertEquals(listOf("file.exportPdf", "review.redact"), populated.disabledCommands)
        assertEquals(listOf("html", "epub", "md"), populated.disabledExportFormats)
        assertTrue(populated.blockExternalNetwork)
        assertEquals("CONFIDENTIAL", populated.lockedWatermark)
        assertEquals("content://mdm.example/Normal.dotx", populated.mandatoryTemplatePath)
        assertTrue(populated.requireAuditLogging)
        assertTrue(populated.lockManagedCompliancePacks)
        assertTrue(populated.blockUserCompliancePacks)
        assertEquals(
            listOf("content://mdm.example/a.json", "/data/b.json"),
            populated.managedCompliancePackPaths,
        )

        val commaSeparated = MdmRestrictionsParser.parseStringList("file.print; file.save , , review.redact")
        assertEquals(listOf("file.print", "file.save", "review.redact"), commaSeparated)

        val blankOptionals = MdmRestrictionsParser.parseFromMap(
            mapOf(
                MdmRestrictionsParser.KEY_LOCKED_WATERMARK to "   ",
                MdmRestrictionsParser.KEY_MANDATORY_TEMPLATE_URI to "\t\n",
            ),
        )
        assertNull(blankOptionals.lockedWatermark)
        assertNull(blankOptionals.mandatoryTemplatePath)
    }

    @Test
    fun packNetworkPolicyExplainsAirgappedAndMdmBlocking() {
        assertNull(PackNetworkPolicy.networkBlockReason(isAirgappedBuild = false, policyBlockExternalNetwork = false))
        assertNotNull(PackNetworkPolicy.networkBlockReason(isAirgappedBuild = true, policyBlockExternalNetwork = false))
        assertNotNull(PackNetworkPolicy.networkBlockReason(isAirgappedBuild = false, policyBlockExternalNetwork = true))
    }

    @Test
    fun auditChainVerifierBuildsVerifiesAndDetectsTampering() {
        val emptyCheck = AuditChainVerifier.verifyJsonlText("   \n\n ")
        assertTrue(emptyCheck.valid)
        assertEquals(0, emptyCheck.entryCount)

        val rec1 = AuditChainVerifier.buildNextRecord(
            seq = 1L,
            timestampUtc = "2026-12-10T20:15:00Z",
            kind = "document_exported",
            documentId = "doc-1",
            detail = "pdfa \"quoted\" \\ slash",
            prevHash = AuditChainVerifier.GENESIS_HASH,
        )
        val rec2 = AuditChainVerifier.buildNextRecord(
            seq = 2L,
            timestampUtc = "2026-12-10T20:15:05Z",
            kind = "redaction_applied",
            documentId = "doc-1",
            detail = "3 marks\nline2",
            prevHash = rec1.entryHash,
        )
        val rec3 = AuditChainVerifier.buildNextRecord(
            seq = 3L,
            timestampUtc = "2026-12-10T20:15:10Z",
            kind = "protection_changed",
            documentId = "doc-1",
            detail = "readOnly",
            prevHash = rec2.entryHash,
        )

        val lines = listOf(
            AuditChainVerifier.toJsonLine(rec1),
            AuditChainVerifier.toJsonLine(rec2),
            AuditChainVerifier.toJsonLine(rec3),
        )

        val validResult = AuditChainVerifier.verifyJsonlLines(lines)
        assertTrue(validResult.valid)
        assertEquals(3, validResult.entryCount)
        assertNull(validResult.failureLine)

        val parsed2 = AuditChainVerifier.parseJsonLine(lines[1])
        assertEquals(rec2, parsed2)

        // Tamper 1: modify detail field on line 2
        val tamperedFieldLines = listOf(
            lines[0],
            lines[1].replace("3 marks", "0 marks"),
            lines[2],
        )
        val fieldTamperResult = AuditChainVerifier.verifyJsonlLines(tamperedFieldLines)
        assertFalse(fieldTamperResult.valid)
        assertEquals(2, fieldTamperResult.failureLine)

        // Tamper 2: delete middle entry (sequence / chain break at line 2)
        val deletedLineResult = AuditChainVerifier.verifyJsonlLines(listOf(lines[0], lines[2]))
        assertFalse(deletedLineResult.valid)
        assertEquals(2, deletedLineResult.failureLine)

        // Tamper 3: swap entries 1 and 2
        val reorderedResult = AuditChainVerifier.verifyJsonlLines(listOf(lines[1], lines[0], lines[2]))
        assertFalse(reorderedResult.valid)
        assertEquals(1, reorderedResult.failureLine)

        // Tamper 4: non-genesis prev_hash on line 1
        val badGenesis = AuditChainVerifier.buildNextRecord(
            seq = 1L,
            timestampUtc = "2026-12-10T20:15:00Z",
            kind = "document_exported",
            documentId = "doc-1",
            detail = "pdf",
            prevHash = "f".repeat(64),
        )
        val badGenesisResult = AuditChainVerifier.verifyJsonlLines(listOf(AuditChainVerifier.toJsonLine(badGenesis)))
        assertFalse(badGenesisResult.valid)
        assertEquals(1, badGenesisResult.failureLine)

        // Tamper 5: malformed JSON
        val malformedResult = AuditChainVerifier.verifyJsonlLines(listOf(lines[0], "{not-json"))
        assertFalse(malformedResult.valid)
        assertEquals(2, malformedResult.failureLine)
    }

    @Test
    fun pkcs12ValidationAndX509SigningRoundTripsAndRejectsInvalidBundles() {
        val (keyPair, cert) = generateTestEcKeyAndSelfSignedCert("Jane Doe")
        val password = "correct-horse-battery".toCharArray()

        val ks = KeyStore.getInstance("PKCS12")
        ks.load(null, null)
        ks.setKeyEntry("signing-key", keyPair.private, password, arrayOf(cert))
        val p12Bytes = ByteArrayOutputStream().use { out ->
            ks.store(out, password)
            out.toByteArray()
        }

        val inspected = Pkcs12ValidationHelper.validateAndInspectPkcs12(p12Bytes, password)
            .getOrThrow()
        assertEquals("signing-key", inspected.alias)
        assertEquals("Jane Doe", inspected.commonName)
        assertEquals("EC", inspected.keyAlgorithm)
        assertTrue(inspected.certificatePem.startsWith("-----BEGIN CERTIFICATE-----"))
        assertTrue(inspected.certificatePem.endsWith("-----END CERTIFICATE-----"))

        // Signing and verification round-trip
        val payload = "Canonical DOCX digest payload".toByteArray(Charsets.UTF_8)
        val signResult = Pkcs12ValidationHelper.signWithPkcs12(p12Bytes, password, payload, "sha256")
            .getOrThrow()
        assertEquals("SHA256withECDSA", signResult.algorithm)
        assertTrue(
            Pkcs12ValidationHelper.verifySignature(
                cert = cert,
                payload = payload,
                signatureBytes = signResult.signatureBytes,
                digestAlgorithm = "sha256",
            ),
        )
        assertFalse(
            Pkcs12ValidationHelper.verifySignature(
                cert = cert,
                payload = "Tampered payload".toByteArray(Charsets.UTF_8),
                signatureBytes = signResult.signatureBytes,
                digestAlgorithm = "sha256",
            ),
        )

        // Wrong password fails
        assertTrue(Pkcs12ValidationHelper.validateAndInspectPkcs12(p12Bytes, "wrong".toCharArray()).isFailure)

        // Empty / corrupt / cert-only PKCS#12 fail
        assertTrue(Pkcs12ValidationHelper.validateAndInspectPkcs12(ByteArray(0)).isFailure)
        assertTrue(Pkcs12ValidationHelper.validateAndInspectPkcs12(byteArrayOf(1, 2, 3, 4)).isFailure)

        val certOnlyKs = KeyStore.getInstance("PKCS12")
        certOnlyKs.load(null, null)
        certOnlyKs.setCertificateEntry("trusted-cert", cert)
        val certOnlyBytes = ByteArrayOutputStream().use { out ->
            certOnlyKs.store(out, password)
            out.toByteArray()
        }
        assertTrue(Pkcs12ValidationHelper.validateAndInspectPkcs12(certOnlyBytes, password).isFailure)

        // Algorithm mapping & DN CN extraction checks
        assertEquals("SHA256withRSA", Pkcs12ValidationHelper.resolveSignatureAlgorithm("RSA", "sha256"))
        assertEquals("SHA384withECDSA", Pkcs12ValidationHelper.resolveSignatureAlgorithm("EC", "sha384"))
        assertEquals("SHA512withRSA", Pkcs12ValidationHelper.resolveSignatureAlgorithm("RSA", "sha512"))
        assertThrows(IllegalArgumentException::class.java) {
            Pkcs12ValidationHelper.resolveSignatureAlgorithm("DSA", "sha256")
        }
        assertThrows(IllegalArgumentException::class.java) {
            Pkcs12ValidationHelper.resolveSignatureAlgorithm("RSA", "md5")
        }
        assertEquals("Alice, Corp", Pkcs12ValidationHelper.extractCommonName("O=Rocx,CN=Alice\\, Corp,C=US"))
        assertEquals("Alice Smith", Pkcs12ValidationHelper.extractCommonName("O=Rocx,CN=Alice Smith,C=US"))
    }

    /**
     * Generates a real EC P-256 keypair and minimal DER-encoded X.509 v3 self-signed certificate
     * using pure JDK crypto APIs (no external test dependencies).
     */
    private fun generateTestEcKeyAndSelfSignedCert(commonName: String): Pair<KeyPair, X509Certificate> {
        val kpg = KeyPairGenerator.getInstance("EC")
        kpg.initialize(ECGenParameterSpec("secp256r1"))
        val keyPair = kpg.generateKeyPair()

        val tbs = buildTbsCertificate(commonName, keyPair.public.encoded)
        val sig = Signature.getInstance("SHA256withECDSA").run {
            initSign(keyPair.private)
            update(tbs)
            sign()
        }
        val sha256WithEcdsaOid = derSequence(derOid(byteArrayOf(0x2A, 0x86.toByte(), 0x48, 0xCE.toByte(), 0x3D, 0x04, 0x03, 0x02)))
        val certDer = derSequence(
            tbs,
            sha256WithEcdsaOid,
            derBitString(sig),
        )
        val cert = CertificateFactory.getInstance("X.509")
            .generateCertificate(certDer.inputStream()) as X509Certificate
        return keyPair to cert
    }

    private fun buildTbsCertificate(commonName: String, spkiDer: ByteArray): ByteArray {
        val version = derContextExplicit(0, derInteger(BigInteger.valueOf(2)))
        val serial = derInteger(BigInteger.valueOf(42))
        val sigAlg = derSequence(derOid(byteArrayOf(0x2A, 0x86.toByte(), 0x48, 0xCE.toByte(), 0x3D, 0x04, 0x03, 0x02)))
        val cnAttr = derSequence(
            derOid(byteArrayOf(0x55, 0x04, 0x03)),
            derUtf8String(commonName),
        )
        val name = derSequence(derSet(cnAttr))
        val now = Date(System.currentTimeMillis() - 60_000L)
        val later = Date(System.currentTimeMillis() + 86_400_000L)
        val validity = derSequence(derUtcTime(now), derUtcTime(later))
        return derSequence(version, serial, sigAlg, name, validity, name, spkiDer)
    }

    private fun derTag(tag: Int, content: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(tag)
        val len = content.size
        when {
            len < 128 -> out.write(len)
            len < 256 -> {
                out.write(0x81)
                out.write(len)
            }
            else -> {
                out.write(0x82)
                out.write((len shr 8) and 0xFF)
                out.write(len and 0xFF)
            }
        }
        out.write(content)
        return out.toByteArray()
    }

    private fun derSequence(vararg parts: ByteArray): ByteArray =
        derTag(0x30, ByteArrayOutputStream().apply { parts.forEach { write(it) } }.toByteArray())

    private fun derSet(vararg parts: ByteArray): ByteArray =
        derTag(0x31, ByteArrayOutputStream().apply { parts.forEach { write(it) } }.toByteArray())

    private fun derContextExplicit(tagNum: Int, inner: ByteArray): ByteArray =
        derTag(0xA0 or tagNum, inner)

    private fun derInteger(value: BigInteger): ByteArray = derTag(0x02, value.toByteArray())

    private fun derOid(encodedBody: ByteArray): ByteArray = derTag(0x06, encodedBody)

    private fun derUtf8String(text: String): ByteArray = derTag(0x0C, text.toByteArray(Charsets.UTF_8))

    private fun derBitString(bytes: ByteArray): ByteArray =
        derTag(0x03, byteArrayOf(0x00) + bytes)

    private fun derUtcTime(date: Date): ByteArray {
        val fmt = java.text.SimpleDateFormat("yyMMddHHmmss'Z'", java.util.Locale.US).apply {
            timeZone = java.util.TimeZone.getTimeZone("UTC")
        }
        return derTag(0x17, fmt.format(date).toByteArray(Charsets.US_ASCII))
    }
}
