package dev.rocx.sandbox

/**
 * JNI bridge invoked inside the `android:isolatedProcess="true"` worker service.
 *
 * The symbol name `Java_dev_rocx_sandbox_IsolatedWorkerBridge_nativeProcessFrame` is
 * exported by `crates/rocx-android-ffi/src/sandbox_bridge.rs`.
 */
object IsolatedWorkerBridge {
    init {
        System.loadLibrary("rocx_android")
    }

    external fun nativeProcessFrame(requestFrame: ByteArray): ByteArray
}
