package dev.rocx.sandbox

import java.io.ByteArrayInputStream
import java.io.IOException
import java.util.concurrent.ExecutionException
import java.util.concurrent.TimeoutException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.rocx_android.AndroidFfiException

class AndroidSandboxTransportTest {

    @Test
    fun boundedByteAccumulatorAppendsAndGrowsAcrossChunksWithinCap() {
        val acc = BoundedByteAccumulator(maxBytes = 10_000)
        val first = ByteArray(4096) { 0x11 }
        val second = ByteArray(4096) { 0x22 }
        val third = ByteArray(123) { 0x33 }

        acc.append(first, 0, first.size)
        acc.append(second, 0, second.size)
        acc.append(third, 0, third.size)
        acc.append(ByteArray(0), 0, 0)

        val result = acc.toByteArray()
        assertEquals(4096 + 4096 + 123, acc.size)
        assertEquals(acc.size, result.size)
        assertArrayEquals(first, result.copyOfRange(0, 4096))
        assertArrayEquals(second, result.copyOfRange(4096, 8192))
        assertArrayEquals(third, result.copyOfRange(8192, 8315))
    }

    @Test
    fun boundedByteAccumulatorRejectsOverflowBeforeAllocating() {
        val acc = BoundedByteAccumulator(maxBytes = 16)
        acc.append(ByteArray(16) { 0x5A }, 0, 16)
        assertEquals(16, acc.size)

        val ex = assertThrows(PayloadTooLargeException::class.java) {
            acc.append(byteArrayOf(0x01), 0, 1)
        }
        assertEquals(16, ex.limitBytes)
        assertEquals(17L, ex.observedBytes)
        assertEquals(16, acc.size)
    }

    @Test
    fun boundedByteAccumulatorValidatesBoundsAndCap() {
        assertThrows(IllegalArgumentException::class.java) {
            BoundedByteAccumulator(maxBytes = -1)
        }

        val acc = BoundedByteAccumulator(maxBytes = 8)
        assertThrows(IndexOutOfBoundsException::class.java) {
            acc.append(byteArrayOf(1, 2, 3), 2, 2)
        }
    }

    @Test
    fun readBoundedReadsExactAndRejectsOversizedStreams() {
        val empty = SandboxPipeFraming.readBounded(ByteArrayInputStream(ByteArray(0)), maxBytes = 64)
        assertEquals(0, empty.size)

        val payload = ByteArray(35_000) { idx -> (idx % 251).toByte() }
        val exact = SandboxPipeFraming.readBounded(
            input = ByteArrayInputStream(payload),
            maxBytes = payload.size,
            chunkSize = 1024,
        )
        assertArrayEquals(payload, exact)

        assertThrows(PayloadTooLargeException::class.java) {
            SandboxPipeFraming.readBounded(
                input = ByteArrayInputStream(payload),
                maxBytes = payload.size - 1,
                chunkSize = 1024,
            )
        }
    }

    @Test
    fun selectChannelSwitchesFromPipeToSharedMemoryAboveOneMegabyte() {
        assertEquals(TransportChannel.PIPE, SandboxPipeFraming.selectChannel(0))
        assertEquals(TransportChannel.PIPE, SandboxPipeFraming.selectChannel(1024))
        assertEquals(
            TransportChannel.PIPE,
            SandboxPipeFraming.selectChannel(SandboxPipeFraming.LARGE_REQUEST_THRESHOLD_BYTES),
        )
        assertEquals(
            TransportChannel.SHARED_MEMORY,
            SandboxPipeFraming.selectChannel(SandboxPipeFraming.LARGE_REQUEST_THRESHOLD_BYTES + 1),
        )
    }

    @Test
    fun clampWallTimeoutMsEnforcesMinimumAndPreventsSignedOverflow() {
        assertEquals(100L, SandboxPipeFraming.clampWallTimeoutMs(0uL))
        assertEquals(100L, SandboxPipeFraming.clampWallTimeoutMs(42uL))
        assertEquals(100L, SandboxPipeFraming.clampWallTimeoutMs(100uL))
        assertEquals(15_000L, SandboxPipeFraming.clampWallTimeoutMs(15_000uL))
        assertEquals(
            SandboxPipeFraming.MAX_WALL_TIMEOUT_MS,
            SandboxPipeFraming.clampWallTimeoutMs(ULong.MAX_VALUE),
        )
    }

    @Test
    fun resolveAndValidateResponseCapsHandleUlongBoundaries() {
        assertThrows(IllegalArgumentException::class.java) {
            SandboxPipeFraming.resolveMaxResponseBytes(0uL)
        }
        assertEquals(512, SandboxPipeFraming.resolveMaxResponseBytes(512uL))
        assertEquals(
            SandboxPipeFraming.DEFAULT_MAX_RESPONSE_BYTES,
            SandboxPipeFraming.resolveMaxResponseBytes(ULong.MAX_VALUE),
        )

        assertTrue(SandboxPipeFraming.validateResponseSize(0, 1uL))
        assertTrue(SandboxPipeFraming.validateResponseSize(128, 128uL))
        assertFalse(SandboxPipeFraming.validateResponseSize(129, 128uL))
        assertTrue(SandboxPipeFraming.validateResponseSize(1024, ULong.MAX_VALUE))
        assertFalse(SandboxPipeFraming.validateResponseSize(-1, ULong.MAX_VALUE))
    }

    @Test
    fun statusDescriptionsAndResetClassificationCoverAllCodes() {
        val codes = listOf(
            SandboxStatusCodes.INVALID_ARGUMENT,
            SandboxStatusCodes.REQUEST_TOO_LARGE,
            SandboxStatusCodes.RESPONSE_TOO_LARGE,
            SandboxStatusCodes.WORKER_FAILED,
            SandboxStatusCodes.IO_ERROR,
            SandboxStatusCodes.INTERNAL_ERROR,
            99,
        )
        for (code in codes) {
            val desc = SandboxPipeFraming.describeStatusError(code)
            assertTrue(desc.contains(code.toString()))
        }

        assertTrue(SandboxPipeFraming.shouldResetConnectionForStatus(SandboxStatusCodes.INTERNAL_ERROR))
        assertFalse(SandboxPipeFraming.shouldResetConnectionForStatus(SandboxStatusCodes.INVALID_ARGUMENT))
        assertFalse(SandboxPipeFraming.shouldResetConnectionForStatus(SandboxStatusCodes.WORKER_FAILED))
    }

    @Test
    fun coordinatorDispatchesValidRequestsAndMapsErrorsToSandboxFailed() {
        val coordinator = SandboxTransportCoordinator(
            maxRequestBytes = 4 * 1024 * 1024,
            maxResponseHardCap = 2 * 1024 * 1024,
        )
        var resetCount = 0

        val smallResponse = byteArrayOf(0x52, 0x58, 0x53, 0x42)
        val out = coordinator.execute(
            requestFrame = ByteArray(256) { 0x01 },
            wallTimeoutMs = 50uL,
            maxResponseBytes = 1024uL,
            onResetConnection = { resetCount++ },
        ) { channel, effectiveTimeoutMs, responseCap ->
            assertEquals(TransportChannel.PIPE, channel)
            assertEquals(100L, effectiveTimeoutMs)
            assertEquals(1024, responseCap)
            SandboxInvocationResult(SandboxStatusCodes.OK, smallResponse)
        }
        assertArrayEquals(smallResponse, out)
        assertEquals(0, resetCount)

        // Large request routes via SHARED_MEMORY
        coordinator.execute(
            requestFrame = ByteArray(SandboxPipeFraming.LARGE_REQUEST_THRESHOLD_BYTES + 10) { 0x02 },
            wallTimeoutMs = 2_000uL,
            maxResponseBytes = ULong.MAX_VALUE,
            onResetConnection = { resetCount++ },
        ) { channel, effectiveTimeoutMs, responseCap ->
            assertEquals(TransportChannel.SHARED_MEMORY, channel)
            assertEquals(2_000L, effectiveTimeoutMs)
            assertEquals(2 * 1024 * 1024, responseCap)
            SandboxInvocationResult(SandboxStatusCodes.OK, smallResponse)
        }

        // Empty request rejected
        assertThrows(AndroidFfiException.SandboxFailed::class.java) {
            coordinator.execute(
                requestFrame = ByteArray(0),
                wallTimeoutMs = 1_000uL,
                maxResponseBytes = 1024uL,
                onResetConnection = { resetCount++ },
            ) { _, _, _ -> SandboxInvocationResult(SandboxStatusCodes.OK, smallResponse) }
        }

        // Oversized response rejected
        val oversizedEx = assertThrows(AndroidFfiException.SandboxFailed::class.java) {
            coordinator.execute(
                requestFrame = ByteArray(64) { 0x03 },
                wallTimeoutMs = 1_000uL,
                maxResponseBytes = 2uL,
                onResetConnection = { resetCount++ },
            ) { _, _, _ -> SandboxInvocationResult(SandboxStatusCodes.OK, smallResponse) }
        }
        assertTrue(oversizedEx.detail.contains("maxResponseBytes"))

        // Worker failure status mapped without connection reset
        val workerEx = assertThrows(AndroidFfiException.SandboxFailed::class.java) {
            coordinator.execute(
                requestFrame = ByteArray(64) { 0x04 },
                wallTimeoutMs = 1_000uL,
                maxResponseBytes = 1024uL,
                onResetConnection = { resetCount++ },
            ) { _, _, _ -> SandboxInvocationResult(SandboxStatusCodes.WORKER_FAILED, ByteArray(0)) }
        }
        assertTrue(workerEx.detail.contains("status=${SandboxStatusCodes.WORKER_FAILED}"))
        assertEquals(0, resetCount)

        // Internal error triggers connection reset
        assertThrows(AndroidFfiException.SandboxFailed::class.java) {
            coordinator.execute(
                requestFrame = ByteArray(64) { 0x05 },
                wallTimeoutMs = 1_000uL,
                maxResponseBytes = 1024uL,
                onResetConnection = { resetCount++ },
            ) { _, _, _ -> SandboxInvocationResult(SandboxStatusCodes.INTERNAL_ERROR, ByteArray(0)) }
        }
        assertEquals(1, resetCount)

        // Unhandled TimeoutException / ExecutionException unwraps and resets connection
        val timeoutEx = assertThrows(AndroidFfiException.SandboxFailed::class.java) {
            coordinator.execute(
                requestFrame = ByteArray(64) { 0x06 },
                wallTimeoutMs = 1_000uL,
                maxResponseBytes = 1024uL,
                onResetConnection = { resetCount++ },
            ) { _, _, _ ->
                throw ExecutionException(TimeoutException("worker stalled"))
            }
        }
        assertTrue(timeoutEx.detail.contains("worker stalled"))
        assertEquals(2, resetCount)

        // Unhandled IOException maps cleanly
        val ioEx = assertThrows(AndroidFfiException.SandboxFailed::class.java) {
            coordinator.execute(
                requestFrame = ByteArray(64) { 0x07 },
                wallTimeoutMs = 1_000uL,
                maxResponseBytes = 1024uL,
                onResetConnection = { resetCount++ },
            ) { _, _, _ ->
                throw IOException("broken pipe")
            }
        }
        assertTrue(ioEx.detail.contains("broken pipe"))
        assertEquals(3, resetCount)
    }
}
