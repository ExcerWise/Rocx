package dev.rocx.sandbox

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.RemoteException
import android.os.SharedMemory
import android.system.OsConstants
import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.ThreadFactory
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock
import uniffi.rocx_android.AndroidFfiException
import uniffi.rocx_android.AndroidSandboxTransport

/**
 * Status codes returned across [IIsolatedSandbox] IPC calls.
 */
object SandboxStatusCodes {
    const val OK: Int = 0
    const val INVALID_ARGUMENT: Int = 1
    const val REQUEST_TOO_LARGE: Int = 2
    const val RESPONSE_TOO_LARGE: Int = 3
    const val WORKER_FAILED: Int = 4
    const val IO_ERROR: Int = 5
    const val INTERNAL_ERROR: Int = 6
}

/**
 * Transport channel selected for sending a request frame to [IsolatedSandboxService].
 */
enum class TransportChannel {
    PIPE,
    SHARED_MEMORY,
}

/**
 * Thrown when a sandbox IPC stream exceeds its configured maximum byte cap.
 */
class PayloadTooLargeException(
    val limitBytes: Int,
    val observedBytes: Long,
    message: String,
) : IOException(message)

/**
 * Bounded byte buffer accumulator that enforces [maxBytes] before growing or copying.
 */
class BoundedByteAccumulator(
    private val maxBytes: Int,
) {
    init {
        require(maxBytes >= 0) { "maxBytes must be non-negative, got $maxBytes" }
    }

    private var buffer: ByteArray = ByteArray(minOf(maxBytes, INITIAL_CAPACITY_BYTES))
    var size: Int = 0
        private set

    fun append(chunk: ByteArray, offset: Int, length: Int) {
        if (offset < 0 || length < 0 || offset > chunk.size - length) {
            throw IndexOutOfBoundsException(
                "invalid slice offset=$offset length=$length for chunk size=${chunk.size}"
            )
        }
        if (length == 0) {
            return
        }

        val nextSizeLong = size.toLong() + length.toLong()
        if (nextSizeLong > maxBytes.toLong()) {
            throw PayloadTooLargeException(
                limitBytes = maxBytes,
                observedBytes = nextSizeLong,
                message = "sandbox IPC payload exceeded cap ($nextSizeLong > $maxBytes bytes)",
            )
        }

        val nextSize = nextSizeLong.toInt()
        ensureCapacity(nextSize)
        System.arraycopy(chunk, offset, buffer, size, length)
        size = nextSize
    }

    fun toByteArray(): ByteArray = buffer.copyOf(size)

    private fun ensureCapacity(required: Int) {
        if (required <= buffer.size) {
            return
        }
        val doubled = minOf(maxBytes.toLong(), maxOf(buffer.size.toLong() * 2L, required.toLong()))
        val newCap = maxOf(required, doubled.toInt())
        buffer = buffer.copyOf(newCap)
    }

    private companion object {
        const val INITIAL_CAPACITY_BYTES = 4096
    }
}

/**
 * Pure framing, validation, cap calculation, and error-mapping helpers for Android sandbox IPC.
 */
object SandboxPipeFraming {
    const val DEFAULT_MAX_REQUEST_BYTES: Int = 192 * 1024 * 1024
    const val DEFAULT_MAX_RESPONSE_BYTES: Int = 192 * 1024 * 1024
    const val LARGE_REQUEST_THRESHOLD_BYTES: Int = 1024 * 1024
    const val MIN_WALL_TIMEOUT_MS: Long = 100L
    const val MAX_WALL_TIMEOUT_MS: Long = 3_600_000L

    fun selectChannel(
        requestSize: Int,
        thresholdBytes: Int = LARGE_REQUEST_THRESHOLD_BYTES,
    ): TransportChannel {
        require(requestSize >= 0) { "requestSize must be non-negative, got $requestSize" }
        require(thresholdBytes >= 0) { "thresholdBytes must be non-negative, got $thresholdBytes" }
        return if (requestSize > thresholdBytes) {
            TransportChannel.SHARED_MEMORY
        } else {
            TransportChannel.PIPE
        }
    }

    fun clampWallTimeoutMs(wallTimeoutMs: ULong): Long {
        val capped = minOf(wallTimeoutMs, MAX_WALL_TIMEOUT_MS.toULong()).toLong()
        return capped.coerceAtLeast(MIN_WALL_TIMEOUT_MS)
    }

    fun resolveMaxResponseBytes(
        maxResponseBytes: ULong,
        hardCapBytes: Int = DEFAULT_MAX_RESPONSE_BYTES,
    ): Int {
        require(hardCapBytes > 0) { "hardCapBytes must be positive, got $hardCapBytes" }
        if (maxResponseBytes == 0uL) {
            throw IllegalArgumentException("maxResponseBytes must be positive")
        }
        return minOf(maxResponseBytes, hardCapBytes.toULong()).toInt()
    }

    fun validateRequestFrame(
        requestFrame: ByteArray,
        maxRequestBytes: Int = DEFAULT_MAX_REQUEST_BYTES,
    ) {
        if (requestFrame.isEmpty()) {
            throw IllegalArgumentException("sandbox request frame must not be empty")
        }
        if (requestFrame.size > maxRequestBytes) {
            throw PayloadTooLargeException(
                limitBytes = maxRequestBytes,
                observedBytes = requestFrame.size.toLong(),
                message = "sandbox request frame ${requestFrame.size} bytes exceeds maximum $maxRequestBytes",
            )
        }
    }

    fun validateResponseSize(responseSize: Int, maxResponseBytes: ULong): Boolean {
        if (responseSize < 0) {
            return false
        }
        return responseSize.toULong() <= maxResponseBytes
    }

    fun readBounded(
        input: InputStream,
        maxBytes: Int,
        chunkSize: Int = 16 * 1024,
    ): ByteArray {
        require(maxBytes >= 0) { "maxBytes must be non-negative, got $maxBytes" }
        require(chunkSize > 0) { "chunkSize must be positive, got $chunkSize" }

        val accumulator = BoundedByteAccumulator(maxBytes)
        val scratch = ByteArray(minOf(chunkSize, maxOf(maxBytes, 1)))
        while (true) {
            val read = input.read(scratch)
            if (read < 0) {
                break
            }
            if (read > 0) {
                accumulator.append(scratch, 0, read)
            }
        }
        return accumulator.toByteArray()
    }

    fun describeStatusError(statusCode: Int): String = when (statusCode) {
        SandboxStatusCodes.INVALID_ARGUMENT ->
            "isolated sandbox rejected request as invalid argument (status=$statusCode)"
        SandboxStatusCodes.REQUEST_TOO_LARGE ->
            "isolated sandbox request exceeded maximum IPC size (status=$statusCode)"
        SandboxStatusCodes.RESPONSE_TOO_LARGE ->
            "isolated sandbox response exceeded maxResponseBytes limit (status=$statusCode)"
        SandboxStatusCodes.WORKER_FAILED ->
            "isolated sandbox worker failed while decoding frame (status=$statusCode)"
        SandboxStatusCodes.IO_ERROR ->
            "isolated sandbox encountered IPC I/O failure (status=$statusCode)"
        SandboxStatusCodes.INTERNAL_ERROR ->
            "isolated sandbox encountered an internal error (status=$statusCode)"
        else ->
            "isolated sandbox returned unexpected status=$statusCode"
    }

    fun shouldResetConnectionForStatus(statusCode: Int): Boolean =
        statusCode == SandboxStatusCodes.INTERNAL_ERROR

    fun classifyFailureDetail(operation: String, cause: Throwable): String {
        val unwrapped = if (cause is ExecutionException && cause.cause != null) {
            cause.cause!!
        } else {
            cause
        }
        val detail = unwrapped.message?.takeIf { it.isNotBlank() } ?: unwrapped::class.java.simpleName
        return "$operation failed: $detail"
    }
}

/**
 * Outcome of one isolated worker IPC call before outer validation.
 */
internal data class SandboxInvocationResult(
    val statusCode: Int,
    val responseBytes: ByteArray,
)

/**
 * Pure request coordinator decoupled from Android Binder/Context for unit testing.
 */
internal class SandboxTransportCoordinator(
    private val maxRequestBytes: Int = SandboxPipeFraming.DEFAULT_MAX_REQUEST_BYTES,
    private val maxResponseHardCap: Int = SandboxPipeFraming.DEFAULT_MAX_RESPONSE_BYTES,
) {
    fun execute(
        requestFrame: ByteArray,
        wallTimeoutMs: ULong,
        maxResponseBytes: ULong,
        onResetConnection: () -> Unit,
        invoke: (
            channel: TransportChannel,
            effectiveTimeoutMs: Long,
            responseCapBytes: Int,
        ) -> SandboxInvocationResult,
    ): ByteArray {
        val effectiveTimeoutMs: Long
        val responseCapBytes: Int
        val channel: TransportChannel
        try {
            SandboxPipeFraming.validateRequestFrame(requestFrame, maxRequestBytes)
            effectiveTimeoutMs = SandboxPipeFraming.clampWallTimeoutMs(wallTimeoutMs)
            responseCapBytes = SandboxPipeFraming.resolveMaxResponseBytes(maxResponseBytes, maxResponseHardCap)
            channel = SandboxPipeFraming.selectChannel(requestFrame.size)
        } catch (t: Throwable) {
            throw AndroidFfiException.SandboxFailed(
                SandboxPipeFraming.classifyFailureDetail("sandbox request validation", t)
            )
        }

        val outcome = try {
            invoke(channel, effectiveTimeoutMs, responseCapBytes)
        } catch (e: AndroidFfiException) {
            throw e
        } catch (t: Throwable) {
            onResetConnection()
            throw AndroidFfiException.SandboxFailed(
                SandboxPipeFraming.classifyFailureDetail("sandbox IPC", t)
            )
        }

        if (outcome.statusCode != SandboxStatusCodes.OK) {
            if (SandboxPipeFraming.shouldResetConnectionForStatus(outcome.statusCode)) {
                onResetConnection()
            }
            throw AndroidFfiException.SandboxFailed(
                SandboxPipeFraming.describeStatusError(outcome.statusCode)
            )
        }

        if (!SandboxPipeFraming.validateResponseSize(outcome.responseBytes.size, maxResponseBytes)) {
            throw AndroidFfiException.SandboxFailed(
                "isolated sandbox response ${outcome.responseBytes.size} bytes exceeded maxResponseBytes=$maxResponseBytes"
            )
        }

        return outcome.responseBytes
    }
}

/**
 * [AndroidSandboxTransport] implementation backed by [IsolatedSandboxService] (`android:isolatedProcess="true"`).
 */
class AndroidSandboxTransportImpl(
    private val context: Context,
) : AndroidSandboxTransport, Closeable {

    private val coordinator = SandboxTransportCoordinator()
    private val requestLock = ReentrantLock()
    private val connectionStateLock = Any()

    private val ioThreadCounter = AtomicInteger(1)
    private val ioExecutor: ExecutorService = Executors.newCachedThreadPool(
        ThreadFactory { runnable ->
            Thread(runnable, "rocx-sandbox-io-${ioThreadCounter.getAndIncrement()}").apply {
                isDaemon = true
            }
        }
    )
    private val callbackExecutor: ExecutorService = Executors.newSingleThreadExecutor(
        ThreadFactory { runnable ->
            Thread(runnable, "rocx-sandbox-binder").apply {
                isDaemon = true
            }
        }
    )

    private var activeConnection: ActiveServiceConnection? = null

    @Suppress("UNUSED_PARAMETER")
    override fun executeRequest(
        requestFrame: ByteArray,
        extraArgs: List<String>,
        wallTimeoutMs: ULong,
        maxMemoryBytes: ULong,
        maxResponseBytes: ULong,
    ): ByteArray = requestLock.withLock {
        coordinator.execute(
            requestFrame = requestFrame,
            wallTimeoutMs = wallTimeoutMs,
            maxResponseBytes = maxResponseBytes,
            onResetConnection = { resetConnection() },
        ) { channel, effectiveTimeoutMs, responseCapBytes ->
            val deadlineNanos = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(effectiveTimeoutMs)
            val connectTimeoutMs = minOf(effectiveTimeoutMs, CONNECT_TIMEOUT_MS)
            val service = obtainService(connectTimeoutMs)

            val remainingMs = remainingTimeoutMs(deadlineNanos)
            if (remainingMs <= 0L) {
                resetConnection()
                throw AndroidFfiException.SandboxFailed(
                    "isolated sandbox timed out connecting after ${effectiveTimeoutMs}ms"
                )
            }

            when (channel) {
                TransportChannel.PIPE ->
                    executeViaPipe(service, requestFrame, responseCapBytes, effectiveTimeoutMs, deadlineNanos)
                TransportChannel.SHARED_MEMORY ->
                    executeViaSharedMemory(service, requestFrame, responseCapBytes, effectiveTimeoutMs, deadlineNanos)
            }
        }
    }

    override fun close() {
        resetConnection()
        ioExecutor.shutdownNow()
        callbackExecutor.shutdownNow()
    }

    private fun obtainService(connectTimeoutMs: Long): IIsolatedSandbox {
        synchronized(connectionStateLock) {
            val existing = activeConnection
            val existingService = existing?.service
            if (existingService != null && existingService.asBinder().isBinderAlive) {
                return existingService
            }
            if (existing != null) {
                unbindQuietly(existing)
                activeConnection = null
            }
        }

        val intent = Intent(context, IsolatedSandboxService::class.java)
        val connection = ActiveServiceConnection()
        val bound = try {
            context.bindService(intent, Context.BIND_AUTO_CREATE, callbackExecutor, connection)
        } catch (t: Throwable) {
            throw AndroidFfiException.SandboxFailed(
                SandboxPipeFraming.classifyFailureDetail("bind IsolatedSandboxService", t)
            )
        }

        if (!bound) {
            unbindQuietly(connection)
            throw AndroidFfiException.SandboxFailed("Context.bindService returned false for IsolatedSandboxService")
        }

        val completed = try {
            connection.readyLatch.await(connectTimeoutMs, TimeUnit.MILLISECONDS)
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            unbindQuietly(connection)
            throw AndroidFfiException.SandboxFailed("interrupted while waiting for IsolatedSandboxService binding")
        }

        if (!completed) {
            unbindQuietly(connection)
            throw AndroidFfiException.SandboxFailed(
                "timed out binding IsolatedSandboxService after ${connectTimeoutMs}ms"
            )
        }

        val service = connection.service
        if (service == null) {
            val failureReason = connection.failureReason ?: "service disconnected before binder ready"
            unbindQuietly(connection)
            throw AndroidFfiException.SandboxFailed("IsolatedSandboxService unavailable: $failureReason")
        }

        synchronized(connectionStateLock) {
            activeConnection?.let { unbindQuietly(it) }
            activeConnection = connection
        }
        return service
    }

    private fun executeViaPipe(
        service: IIsolatedSandbox,
        requestFrame: ByteArray,
        maxResponseCap: Int,
        effectiveTimeoutMs: Long,
        deadlineNanos: Long,
    ): SandboxInvocationResult {
        val reqPipe = ParcelFileDescriptor.createPipe()
        val respPipe = ParcelFileDescriptor.createPipe()
        val reqReadFd = reqPipe[0]
        val reqWriteFd = reqPipe[1]
        val respReadFd = respPipe[0]
        val respWriteFd = respPipe[1]

        var writerFuture: Future<Unit>? = null
        var readerFuture: Future<ByteArray>? = null
        var binderFuture: Future<Int>? = null

        try {
            writerFuture = ioExecutor.submit<Unit> {
                ParcelFileDescriptor.AutoCloseOutputStream(reqWriteFd).use { out ->
                    out.write(requestFrame)
                    out.flush()
                }
            }
            readerFuture = ioExecutor.submit<ByteArray> {
                ParcelFileDescriptor.AutoCloseInputStream(respReadFd).use { input ->
                    SandboxPipeFraming.readBounded(input, maxResponseCap)
                }
            }
            binderFuture = ioExecutor.submit<Int> {
                try {
                    service.processPipe(reqReadFd, respWriteFd, maxResponseCap.toLong())
                } finally {
                    closeQuietly(reqReadFd)
                    closeQuietly(respWriteFd)
                }
            }

            val status = awaitFuture(binderFuture, deadlineNanos, effectiveTimeoutMs)
            closeQuietly(reqReadFd)
            closeQuietly(respWriteFd)

            val responseBytes = awaitFuture(
                readerFuture,
                deadlineNanos,
                effectiveTimeoutMs,
                minWaitMs = POST_BINDER_DRAIN_GRACE_MS,
            )

            if (status != SandboxStatusCodes.OK) {
                writerFuture.cancel(true)
                return SandboxInvocationResult(status, ByteArray(0))
            }

            awaitFuture(
                writerFuture,
                deadlineNanos,
                effectiveTimeoutMs,
                minWaitMs = POST_BINDER_DRAIN_GRACE_MS,
            )
            return SandboxInvocationResult(status, responseBytes)
        } catch (e: TimeoutException) {
            resetConnection()
            cancelFutures(binderFuture, writerFuture, readerFuture)
            throw AndroidFfiException.SandboxFailed(
                "isolated sandbox timed out after ${effectiveTimeoutMs}ms"
            )
        } catch (e: RemoteException) {
            resetConnection()
            cancelFutures(binderFuture, writerFuture, readerFuture)
            throw AndroidFfiException.SandboxFailed(
                "isolated sandbox RemoteException: ${e.message ?: e::class.java.simpleName}"
            )
        } catch (e: AndroidFfiException) {
            cancelFutures(binderFuture, writerFuture, readerFuture)
            throw e
        } catch (t: Throwable) {
            val unwrapped = unwrapExecutionException(t)
            if (unwrapped is RemoteException) {
                resetConnection()
            }
            cancelFutures(binderFuture, writerFuture, readerFuture)
            throw AndroidFfiException.SandboxFailed(
                SandboxPipeFraming.classifyFailureDetail("pipe sandbox execution", unwrapped)
            )
        } finally {
            closeQuietly(reqReadFd)
            closeQuietly(reqWriteFd)
            closeQuietly(respReadFd)
            closeQuietly(respWriteFd)
        }
    }

    private fun executeViaSharedMemory(
        service: IIsolatedSandbox,
        requestFrame: ByteArray,
        maxResponseCap: Int,
        effectiveTimeoutMs: Long,
        deadlineNanos: Long,
    ): SandboxInvocationResult {
        val sharedMem = SharedMemory.create("rocx_sandbox_req", requestFrame.size)
        val respPipe = ParcelFileDescriptor.createPipe()
        val respReadFd = respPipe[0]
        val respWriteFd = respPipe[1]

        var readerFuture: Future<ByteArray>? = null
        var binderFuture: Future<Int>? = null

        try {
            val mapped = sharedMem.mapReadWrite()
            try {
                mapped.put(requestFrame)
            } finally {
                SharedMemory.unmap(mapped)
            }
            sharedMem.setProtect(OsConstants.PROT_READ)

            readerFuture = ioExecutor.submit<ByteArray> {
                ParcelFileDescriptor.AutoCloseInputStream(respReadFd).use { input ->
                    SandboxPipeFraming.readBounded(input, maxResponseCap)
                }
            }
            binderFuture = ioExecutor.submit<Int> {
                try {
                    service.processSharedMemory(
                        sharedMem,
                        requestFrame.size,
                        respWriteFd,
                        maxResponseCap.toLong(),
                    )
                } finally {
                    closeQuietly(respWriteFd)
                    closeQuietly(sharedMem)
                }
            }

            val status = awaitFuture(binderFuture, deadlineNanos, effectiveTimeoutMs)
            closeQuietly(respWriteFd)
            closeQuietly(sharedMem)

            val responseBytes = awaitFuture(
                readerFuture,
                deadlineNanos,
                effectiveTimeoutMs,
                minWaitMs = POST_BINDER_DRAIN_GRACE_MS,
            )
            return SandboxInvocationResult(status, responseBytes)
        } catch (e: TimeoutException) {
            resetConnection()
            cancelFutures(binderFuture, readerFuture)
            throw AndroidFfiException.SandboxFailed(
                "isolated sandbox SharedMemory request timed out after ${effectiveTimeoutMs}ms"
            )
        } catch (e: RemoteException) {
            resetConnection()
            cancelFutures(binderFuture, readerFuture)
            throw AndroidFfiException.SandboxFailed(
                "isolated sandbox RemoteException: ${e.message ?: e::class.java.simpleName}"
            )
        } catch (e: AndroidFfiException) {
            cancelFutures(binderFuture, readerFuture)
            throw e
        } catch (t: Throwable) {
            val unwrapped = unwrapExecutionException(t)
            if (unwrapped is RemoteException) {
                resetConnection()
            }
            cancelFutures(binderFuture, readerFuture)
            throw AndroidFfiException.SandboxFailed(
                SandboxPipeFraming.classifyFailureDetail("SharedMemory sandbox execution", unwrapped)
            )
        } finally {
            closeQuietly(respReadFd)
            closeQuietly(respWriteFd)
            closeQuietly(sharedMem)
        }
    }

    private fun <T> awaitFuture(
        future: Future<T>,
        deadlineNanos: Long,
        effectiveTimeoutMs: Long,
        minWaitMs: Long = 0L,
    ): T {
        val waitMs = maxOf(remainingTimeoutMs(deadlineNanos), minWaitMs)
        if (waitMs <= 0L) {
            throw TimeoutException("sandbox deadline elapsed (${effectiveTimeoutMs}ms)")
        }
        return try {
            future.get(waitMs, TimeUnit.MILLISECONDS)
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            throw AndroidFfiException.SandboxFailed("interrupted waiting for isolated sandbox worker")
        } catch (e: ExecutionException) {
            throw (e.cause ?: e)
        }
    }

    private fun remainingTimeoutMs(deadlineNanos: Long): Long {
        val remainingNanos = deadlineNanos - System.nanoTime()
        return if (remainingNanos <= 0L) 0L else TimeUnit.NANOSECONDS.toMillis(remainingNanos).coerceAtLeast(1L)
    }

    private fun resetConnection() {
        val previous = synchronized(connectionStateLock) {
            val existing = activeConnection
            activeConnection = null
            existing
        }
        if (previous != null) {
            unbindQuietly(previous)
        }
    }

    private fun unbindQuietly(connection: ServiceConnection) {
        try {
            context.unbindService(connection)
        } catch (_: IllegalArgumentException) {
            // Connection was already unbound or never registered.
        } catch (_: Throwable) {
            // Ignore teardown errors during reset.
        }
    }

    private fun cancelFutures(vararg futures: Future<*>?) {
        for (future in futures) {
            future?.cancel(true)
        }
    }

    private fun unwrapExecutionException(t: Throwable): Throwable =
        if (t is ExecutionException && t.cause != null) t.cause!! else t

    private fun closeQuietly(closeable: Closeable?) {
        if (closeable == null) return
        try {
            closeable.close()
        } catch (_: Throwable) {
            // Ignore close failures during cleanup.
        }
    }

    private inner class ActiveServiceConnection : ServiceConnection {
        val readyLatch = CountDownLatch(1)

        @Volatile
        var service: IIsolatedSandbox? = null

        @Volatile
        var failureReason: String? = null

        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            service = IIsolatedSandbox.Stub.asInterface(binder)
            if (service == null) {
                failureReason = "asInterface returned null"
            }
            readyLatch.countDown()
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            service = null
            failureReason = "service disconnected"
            readyLatch.countDown()
            clearIfCurrent()
        }

        override fun onBindingDied(name: ComponentName?) {
            service = null
            failureReason = "binding died"
            readyLatch.countDown()
            clearIfCurrent()
        }

        override fun onNullBinding(name: ComponentName?) {
            service = null
            failureReason = "service returned null IBinder"
            readyLatch.countDown()
            clearIfCurrent()
        }

        private fun clearIfCurrent() {
            synchronized(connectionStateLock) {
                if (activeConnection === this) {
                    activeConnection = null
                }
            }
        }
    }

    private companion object {
        const val CONNECT_TIMEOUT_MS = 10_000L
        const val POST_BINDER_DRAIN_GRACE_MS = 500L
    }
}
