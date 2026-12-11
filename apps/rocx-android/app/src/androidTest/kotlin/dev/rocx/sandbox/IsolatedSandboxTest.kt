package dev.rocx.sandbox

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.os.Parcel
import android.os.Process
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.rocx_android.AndroidAppRuntime
import uniffi.rocx_android.AndroidFfiException
import uniffi.rocx_android.AndroidSandboxTransport

@RunWith(AndroidJUnit4::class)
class IsolatedSandboxTest {

    @Test
    fun isolatedServiceManifestDeclaresIsolatedNonExportedProcess() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val info = context.packageManager.getServiceInfo(
            ComponentName(context, IsolatedSandboxService::class.java),
            PackageManager.ComponentInfoFlags.of(0L),
        )
        assertTrue(
            "IsolatedSandboxService must declare android:isolatedProcess=true",
            (info.flags and ServiceInfo.FLAG_ISOLATED_PROCESS) != 0,
        )
        assertTrue("IsolatedSandboxService must declare android:exported=false", !info.exported)
    }

    @Test
    fun liveIsolatedServiceCannotReadAppFilesDirOrOpenOutboundSockets() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val canaryFile = File(context.filesDir, "isolated_sandbox_canary.txt")
        canaryFile.writeText("rocx-private-canary")

        val readyLatch = CountDownLatch(1)
        var probeBinder: IBinder? = null
        val connection = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
                probeBinder = service
                readyLatch.countDown()
            }

            override fun onServiceDisconnected(name: ComponentName?) {
                probeBinder = null
            }

            override fun onBindingDied(name: ComponentName?) {
                readyLatch.countDown()
            }

            override fun onNullBinding(name: ComponentName?) {
                readyLatch.countDown()
            }
        }

        val intent = Intent(context, IsolatedSandboxService::class.java).apply {
            action = IsolatedSandboxService.ACTION_ISOLATION_PROBE
        }
        try {
            assertTrue(
                "bindService to IsolatedSandboxService probe failed",
                context.bindService(intent, connection, Context.BIND_AUTO_CREATE),
            )
            assertTrue(
                "Timed out waiting for IsolatedSandboxService probe binder",
                readyLatch.await(10, TimeUnit.SECONDS),
            )
            val binder = probeBinder
            assertNotNull("Expected non-null probe IBinder", binder)

            val data = Parcel.obtain()
            val reply = Parcel.obtain()
            try {
                data.writeInterfaceToken(IsolatedSandboxService.PROBE_INTERFACE_DESCRIPTOR)
                data.writeString(canaryFile.absolutePath)
                data.writeString("1.1.1.1")
                data.writeInt(80)

                assertTrue(
                    binder!!.transact(
                        IsolatedSandboxService.PROBE_TRANSACTION_CODE,
                        data,
                        reply,
                        0,
                    )
                )
                reply.readException()

                val isIsolated = reply.readInt() == 1
                val serviceUid = reply.readInt()
                val fileReadBlocked = reply.readInt() == 1
                val fileDetail = reply.readString().orEmpty()
                val socketBlocked = reply.readInt() == 1
                val socketDetail = reply.readString().orEmpty()

                assertTrue("Service must report Process.isIsolated() == true", isIsolated)
                assertNotEquals(
                    "Isolated service must run under an isolated UID distinct from app UID",
                    Process.myUid(),
                    serviceUid,
                )
                assertTrue(
                    "Isolated service unexpectedly read app filesDir canary: $fileDetail",
                    fileReadBlocked,
                )
                assertTrue(
                    "Isolated service unexpectedly opened outbound/AF_INET socket: $socketDetail",
                    socketBlocked,
                )
            } finally {
                data.recycle()
                reply.recycle()
            }
        } finally {
            try {
                context.unbindService(connection)
            } catch (_: IllegalArgumentException) {
                // Already unbound.
            }
            canaryFile.delete()
        }
    }

    @Test
    fun transportProcessesValidPipeAndSharedMemoryFramesAndRejectsInvalidOrOversized() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val transport = AndroidSandboxTransportImpl(context)

        var capturedValidFrame: ByteArray? = null
        val capturingTransport = object : AndroidSandboxTransport {
            override fun executeRequest(
                requestFrame: ByteArray,
                extraArgs: List<String>,
                wallTimeoutMs: ULong,
                maxMemoryBytes: ULong,
                maxResponseBytes: ULong,
            ): ByteArray {
                if (capturedValidFrame == null) {
                    capturedValidFrame = requestFrame.copyOf()
                }
                return transport.executeRequest(
                    requestFrame,
                    extraArgs,
                    wallTimeoutMs,
                    maxMemoryBytes,
                    maxResponseBytes,
                )
            }
        }

        try {
            val runtime = AndroidAppRuntime(
                filesDir = context.filesDir.absolutePath,
                transport = capturingTransport,
                auditSink = null,
            )
            try {
                // 1. Small request via ParcelFileDescriptor pipe
                val smallDoc = runtime.openDocumentBytes(
                    bytes = "Hello isolated sandbox!".toByteArray(Charsets.UTF_8),
                    displayName = "sample.txt",
                    extensionHint = "txt",
                    elevated = false,
                    skipEmbeddedMedia = false,
                )
                smallDoc.use {
                    assertEquals("Hello isolated sandbox!", it.activeParagraphText())
                }

                // 2. Large (> 1 MiB) request via SharedMemory
                val largePayload = ("Rocx isolated SharedMemory test line.\n")
                    .repeat(32_000)
                    .toByteArray(Charsets.UTF_8)
                assertTrue(largePayload.size > SandboxPipeFraming.LARGE_REQUEST_THRESHOLD_BYTES)
                val largeDoc = runtime.openDocumentBytes(
                    bytes = largePayload,
                    displayName = "large.txt",
                    extensionHint = "txt",
                    elevated = false,
                    skipEmbeddedMedia = false,
                )
                largeDoc.use {
                    assertTrue(it.summary().wordCount > 0uL)
                }

                // 3. Invalid request frame is cleanly rejected without crashing the service
                assertThrows(AndroidFfiException.SandboxFailed::class.java) {
                    transport.executeRequest(
                        requestFrame = byteArrayOf(0x01, 0x02, 0x03, 0x04),
                        extraArgs = emptyList(),
                        wallTimeoutMs = 5_000uL,
                        maxMemoryBytes = 64uL * 1024uL * 1024uL,
                        maxResponseBytes = 1024uL * 1024uL,
                    )
                }

                // 4. Response exceeding maxResponseBytes is rejected
                val validFrame = capturedValidFrame
                assertNotNull("Expected captured RXSB v1 frame", validFrame)
                assertThrows(AndroidFfiException.SandboxFailed::class.java) {
                    transport.executeRequest(
                        requestFrame = validFrame!!,
                        extraArgs = emptyList(),
                        wallTimeoutMs = 5_000uL,
                        maxMemoryBytes = 64uL * 1024uL * 1024uL,
                        maxResponseBytes = 4uL,
                    )
                }

                // 5. Service stays healthy after invalid/oversized errors
                val recoveryDoc = runtime.openDocumentBytes(
                    bytes = "Recovered after error".toByteArray(Charsets.UTF_8),
                    displayName = "recovered.txt",
                    extensionHint = "txt",
                    elevated = false,
                    skipEmbeddedMedia = false,
                )
                recoveryDoc.use {
                    assertEquals("Recovered after error", it.activeParagraphText())
                }
            } finally {
                runtime.close()
            }
        } finally {
            transport.close()
        }
    }
}
