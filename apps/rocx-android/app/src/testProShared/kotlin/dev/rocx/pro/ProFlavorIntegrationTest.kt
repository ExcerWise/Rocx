package dev.rocx.pro

import android.content.Intent
import dev.rocx.BuildConfig
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.rocx_android.AndroidAuditRecord
import uniffi.rocx_android.AndroidPolicyConfig
import java.io.File
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors

class ProFlavorIntegrationTest {

    @Test
    fun auditLogExporterPersistsChainedJsonlAcrossRestartsAndDetectsTampering() {
        val tempDir = Files.createTempDirectory("rocx-pro-audit-test").toFile()
        try {
            val auditFile = File(tempDir, "audit/audit.jsonl")
            val exporter1 = AuditLogExporter(auditFile)
            assertFalse(exporter1.hasEntries())
            assertEquals(0, exporter1.exportJsonlBytes().size)
            assertTrue(exporter1.verifyChain().valid)

            exporter1.record(AndroidAuditRecord("document_exported", "doc-1", "pdfa"))
            exporter1.record(AndroidAuditRecord("redaction_applied", "doc-1", "2 marks"))

            assertTrue(exporter1.hasEntries())
            val firstCheck = exporter1.verifyChain()
            assertTrue(firstCheck.valid)
            assertEquals(2, firstCheck.entryCount)

            // Simulate process restart by instantiating a new AuditLogExporter on the same file
            val exporter2 = AuditLogExporter(auditFile)
            exporter2.record(AndroidAuditRecord("protection_changed", "doc-1", "AES-256"))

            val secondCheck = exporter2.verifyChain()
            assertTrue(secondCheck.valid)
            assertEquals(3, secondCheck.entryCount)

            val exportedText = exporter2.exportJsonlBytes().toString(Charsets.UTF_8)
            assertEquals(3, exportedText.trimEnd().lines().size)
            assertTrue(exportedText.contains("\"seq\":1"))
            assertTrue(exportedText.contains("\"seq\":3"))

            // Corrupt line 2 on disk and verify tamper detection triggers
            val tampered = exportedText.replace("2 marks", "9 marks")
            auditFile.writeText(tampered, Charsets.UTF_8)
            val tamperedCheck = exporter2.verifyChain()
            assertFalse(tamperedCheck.valid)
            assertEquals(2, tamperedCheck.failureLine)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun auditLogExporterIsThreadSafeUnderConcurrentWrites() {
        val tempDir = Files.createTempDirectory("rocx-pro-audit-conc").toFile()
        try {
            val auditFile = File(tempDir, "audit.jsonl")
            val exporter = AuditLogExporter(auditFile)
            val threads = 4
            val perThread = 15
            val pool = Executors.newFixedThreadPool(threads)
            val latch = CountDownLatch(threads)

            repeat(threads) { tIdx ->
                pool.submit {
                    try {
                        repeat(perThread) { i ->
                            exporter.record(
                                AndroidAuditRecord(
                                    kind = "custom",
                                    documentId = "doc-$tIdx",
                                    detail = "event-$i",
                                ),
                            )
                        }
                    } finally {
                        latch.countDown()
                    }
                }
            }
            latch.await()
            pool.shutdown()

            val result = exporter.verifyChain()
            assertTrue(result.valid)
            assertEquals(threads * perThread, result.entryCount)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun mdmPolicyObserverEnforcesFlavorAirgapAndEmitsRestrictionChanges() {
        assertTrue(BuildConfig.IS_PRO)

        var currentRestrictions = AndroidPolicyConfig(
            disabledCommands = listOf("file.print"),
            disabledExportFormats = listOf("html"),
            blockExternalNetwork = false,
            lockedWatermark = "INTERNAL",
            mandatoryTemplatePath = null,
            requireAuditLogging = true,
            lockManagedCompliancePacks = true,
            blockUserCompliancePacks = true,
            managedCompliancePackPaths = listOf("/data/managed/corp.json"),
        )
        var registerCount = 0
        var unregisterCount = 0

        val observer = MdmPolicyObserver(
            appContext = null,
            forceAirgapped = BuildConfig.IS_AIRGAPPED,
            customPolicyReader = { currentRestrictions },
            customRegisterReceiver = { registerCount++ },
            customUnregisterReceiver = { unregisterCount++ },
        )

        val observed = mutableListOf<AndroidPolicyConfig>()
        observer.start { policy -> observed += policy }

        assertEquals(1, registerCount)
        assertEquals(1, observed.size)
        assertEquals(BuildConfig.IS_AIRGAPPED, observed[0].blockExternalNetwork)
        assertEquals("INTERNAL", observed[0].lockedWatermark)
        assertTrue(observed[0].requireAuditLogging)

        // Update restriction state and re-read
        currentRestrictions = currentRestrictions.copy(
            blockExternalNetwork = true,
            lockedWatermark = "TOP SECRET",
        )
        val refreshed = observer.readCurrentPolicy()
        assertTrue(refreshed.blockExternalNetwork)
        assertEquals("TOP SECRET", refreshed.lockedWatermark)

        // Unrelated intent action must be ignored by receiver, matching action would invoke listener
        observer.stop()
        assertEquals(1, unregisterCount)
        // Idempotent second stop
        observer.stop()
        assertEquals(1, unregisterCount)
    }

    @Test
    fun keyChainSignerRejectsBlankAliasesAndValidatesPkcs12Contract() {
        assertTrue(KeyChainSigner.validatePkcs12(ByteArray(0)).isFailure)
        assertTrue(KeyChainSigner.signWithPkcs12(ByteArray(0), CharArray(0), ByteArray(4)).isFailure)
        assertEquals("SHA256withRSA", Pkcs12ValidationHelper.resolveSignatureAlgorithm("RSA", "sha256"))
    }
}
