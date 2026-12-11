package dev.rocx.io

import android.os.Bundle
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.print.PageRange
import android.print.PrintAttributes
import android.print.PrintDocumentAdapter
import android.print.PrintDocumentInfo
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.rocx_android.AndroidDocumentHandle
import java.io.FileOutputStream

/**
 * Android [PrintDocumentAdapter] that exports the active document to PDF on a background
 * coroutine and streams the PDF bytes into the system print spooler [ParcelFileDescriptor].
 */
class RocxPrintAdapter(
    private val doc: AndroidDocumentHandle,
    private val documentName: String,
    private val scope: CoroutineScope,
) : PrintDocumentAdapter() {
    private var activeJob: Job? = null

    override fun onLayout(
        oldAttributes: PrintAttributes?,
        newAttributes: PrintAttributes,
        cancellationSignal: CancellationSignal,
        callback: LayoutResultCallback,
        extras: Bundle?,
    ) {
        if (cancellationSignal.isCanceled) {
            callback.onLayoutCancelled()
            return
        }

        activeJob?.cancel()
        val job = scope.launch(Dispatchers.IO) {
            try {
                val pageCount = doc.summary().pageCount.toInt().coerceAtLeast(1)
                if (cancellationSignal.isCanceled) {
                    callback.onLayoutCancelled()
                    return@launch
                }
                val info = PrintDocumentInfo.Builder(documentName.ifBlank { "Rocx Document" })
                    .setContentType(PrintDocumentInfo.CONTENT_TYPE_DOCUMENT)
                    .setPageCount(pageCount)
                    .build()
                callback.onLayoutFinished(info, true)
            } catch (t: Throwable) {
                callback.onLayoutFailed(t.message ?: "Failed to prepare print layout")
            }
        }
        activeJob = job
        cancellationSignal.setOnCancelListener {
            job.cancel()
            callback.onLayoutCancelled()
        }
    }

    override fun onWrite(
        pages: Array<out PageRange>,
        destination: ParcelFileDescriptor,
        cancellationSignal: CancellationSignal,
        callback: WriteResultCallback,
    ) {
        if (cancellationSignal.isCanceled) {
            callback.onWriteCancelled()
            return
        }

        activeJob?.cancel()
        val job = scope.launch(Dispatchers.IO) {
            try {
                val pdfBytes = doc.exportToBytes("pdf")
                if (cancellationSignal.isCanceled) {
                    callback.onWriteCancelled()
                    return@launch
                }
                FileOutputStream(destination.fileDescriptor).use { out ->
                    out.write(pdfBytes)
                    out.flush()
                }
                callback.onWriteFinished(arrayOf(PageRange.ALL_PAGES))
            } catch (t: Throwable) {
                callback.onWriteFailed(t.message ?: "Failed to export document for printing")
            }
        }
        activeJob = job
        cancellationSignal.setOnCancelListener {
            job.cancel()
            callback.onWriteCancelled()
        }
    }

    override fun onFinish() {
        activeJob?.cancel()
        activeJob = null
        super.onFinish()
    }
}
