package dev.rocx.sandbox

import android.app.Service
import android.content.Intent
import android.os.Binder
import android.os.IBinder
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.SharedMemory
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import dev.rocx.BuildConfig
import java.io.Closeable
import java.io.FileInputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer

/**
 * Isolated Android service (`android:isolatedProcess="true"`) executing untrusted document imports
 * through [IsolatedWorkerBridge.nativeProcessFrame].
 */
class IsolatedSandboxService : Service() {

    private val sandboxBinder = object : IIsolatedSandbox.Stub() {
        override fun processPipe(
            requestReadFd: ParcelFileDescriptor?,
            responseWriteFd: ParcelFileDescriptor?,
            maxResponseBytes: Long,
        ): Int {
            try {
                if (requestReadFd == null || responseWriteFd == null || maxResponseBytes <= 0L) {
                    return SandboxStatusCodes.INVALID_ARGUMENT
                }

                val requestBytes = ParcelFileDescriptor.AutoCloseInputStream(requestReadFd).use { input ->
                    SandboxPipeFraming.readBounded(
                        input = input,
                        maxBytes = SandboxPipeFraming.DEFAULT_MAX_REQUEST_BYTES,
                    )
                }

                if (requestBytes.isEmpty()) {
                    return SandboxStatusCodes.INVALID_ARGUMENT
                }

                val responseBytes = IsolatedWorkerBridge.nativeProcessFrame(requestBytes)
                if (responseBytes.size.toLong() > maxResponseBytes) {
                    return SandboxStatusCodes.RESPONSE_TOO_LARGE
                }

                ParcelFileDescriptor.AutoCloseOutputStream(responseWriteFd).use { output ->
                    output.write(responseBytes)
                    output.flush()
                }
                return SandboxStatusCodes.OK
            } catch (t: Throwable) {
                return mapWorkerThrowableToStatus(t)
            } finally {
                closeQuietly(requestReadFd)
                closeQuietly(responseWriteFd)
            }
        }

        override fun processSharedMemory(
            requestMem: SharedMemory?,
            requestLen: Int,
            responseWriteFd: ParcelFileDescriptor?,
            maxResponseBytes: Long,
        ): Int {
            var mappedBuffer: ByteBuffer? = null
            try {
                if (
                    requestMem == null ||
                    responseWriteFd == null ||
                    requestLen <= 0 ||
                    maxResponseBytes <= 0L
                ) {
                    return SandboxStatusCodes.INVALID_ARGUMENT
                }

                if (requestLen > SandboxPipeFraming.DEFAULT_MAX_REQUEST_BYTES) {
                    return SandboxStatusCodes.REQUEST_TOO_LARGE
                }

                if (requestLen > requestMem.size) {
                    return SandboxStatusCodes.INVALID_ARGUMENT
                }

                val requestBytes = ByteArray(requestLen)
                mappedBuffer = requestMem.mapReadOnly()
                try {
                    mappedBuffer.get(requestBytes)
                } finally {
                    SharedMemory.unmap(mappedBuffer)
                    mappedBuffer = null
                }

                val responseBytes = IsolatedWorkerBridge.nativeProcessFrame(requestBytes)
                if (responseBytes.size.toLong() > maxResponseBytes) {
                    return SandboxStatusCodes.RESPONSE_TOO_LARGE
                }

                ParcelFileDescriptor.AutoCloseOutputStream(responseWriteFd).use { output ->
                    output.write(responseBytes)
                    output.flush()
                }
                return SandboxStatusCodes.OK
            } catch (t: Throwable) {
                return mapWorkerThrowableToStatus(t)
            } finally {
                mappedBuffer?.let { buf ->
                    try {
                        SharedMemory.unmap(buf)
                    } catch (_: Throwable) {
                        // Ignore unmap cleanup errors.
                    }
                }
                closeQuietly(requestMem)
                closeQuietly(responseWriteFd)
            }
        }
    }

    private val isolationProbeBinder: Binder? by lazy {
        if (!BuildConfig.DEBUG) {
            null
        } else {
            object : Binder() {
                override fun onTransact(
                    code: Int,
                    data: Parcel,
                    reply: Parcel?,
                    flags: Int,
                ): Boolean {
                    if (code != PROBE_TRANSACTION_CODE || reply == null) {
                        return super.onTransact(code, data, reply, flags)
                    }
                    data.enforceInterface(PROBE_INTERFACE_DESCRIPTOR)
                    val canaryPath = data.readString().orEmpty()
                    val socketHost = data.readString().orEmpty()
                    val socketPort = data.readInt()

                    val isIsolated = Process.isIsolated()
                    val uid = Process.myUid()
                    val (fileBlocked, fileDetail) = probeCanaryFileReadBlocked(canaryPath)
                    val (socketBlocked, socketDetail) = probeOutboundSocketBlocked(socketHost, socketPort)

                    reply.writeNoException()
                    reply.writeInt(if (isIsolated) 1 else 0)
                    reply.writeInt(uid)
                    reply.writeInt(if (fileBlocked) 1 else 0)
                    reply.writeString(fileDetail)
                    reply.writeInt(if (socketBlocked) 1 else 0)
                    reply.writeString(socketDetail)
                    return true
                }
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder {
        if (BuildConfig.DEBUG && intent?.action == ACTION_ISOLATION_PROBE) {
            isolationProbeBinder?.let { return it }
        }
        return sandboxBinder
    }

    private fun mapWorkerThrowableToStatus(t: Throwable): Int = when (t) {
        is PayloadTooLargeException -> SandboxStatusCodes.REQUEST_TOO_LARGE
        is IOException -> SandboxStatusCodes.IO_ERROR
        is IllegalArgumentException,
        is IllegalStateException,
        is RuntimeException,
        is LinkageError -> SandboxStatusCodes.WORKER_FAILED
        else -> SandboxStatusCodes.INTERNAL_ERROR
    }

    private fun closeQuietly(closeable: Closeable?) {
        if (closeable == null) return
        try {
            closeable.close()
        } catch (_: Throwable) {
            // Ignore close errors during worker cleanup.
        }
    }

    private fun probeCanaryFileReadBlocked(canaryPath: String): Pair<Boolean, String> {
        if (canaryPath.isBlank()) {
            return false to "empty canary path"
        }
        return try {
            FileInputStream(canaryPath).use { stream ->
                val firstByte = stream.read()
                false to "unexpectedly opened $canaryPath (firstByte=$firstByte)"
            }
        } catch (t: Throwable) {
            true to "${t::class.java.simpleName}: ${t.message.orEmpty()}"
        }
    }

    private fun probeOutboundSocketBlocked(host: String, port: Int): Pair<Boolean, String> {
        return try {
            val fd = Os.socket(OsConstants.AF_INET, OsConstants.SOCK_STREAM, 0)
            try {
                Socket().use { socket ->
                    socket.connect(InetSocketAddress(host, port), 500)
                }
                false to "unexpectedly opened AF_INET socket and connected to $host:$port"
            } finally {
                Os.close(fd)
            }
        } catch (e: ErrnoException) {
            val blocked = e.errno == OsConstants.EACCES || e.errno == OsConstants.EPERM
            blocked to "ErrnoException(errno=${e.errno}): ${e.message.orEmpty()}"
        } catch (t: Throwable) {
            val msg = t.message.orEmpty()
            val blocked = t is SecurityException ||
                msg.contains("EACCES", ignoreCase = true) ||
                msg.contains("EPERM", ignoreCase = true) ||
                msg.contains("Permission denied", ignoreCase = true)
            blocked to "${t::class.java.simpleName}: $msg"
        }
    }

    internal companion object {
        const val ACTION_ISOLATION_PROBE = "dev.rocx.sandbox.ACTION_ISOLATION_PROBE"
        const val PROBE_INTERFACE_DESCRIPTOR = "dev.rocx.sandbox.IIsolationProbe"
        const val PROBE_TRANSACTION_CODE = IBinder.FIRST_CALL_TRANSACTION
    }
}
