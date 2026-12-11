package dev.rocx.input

import android.content.Context
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.util.AttributeSet
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.core.view.AccessibilityDelegateCompat
import androidx.core.view.ContentInfoCompat
import androidx.core.view.OnReceiveContentListener
import androidx.core.view.ViewCompat
import androidx.core.view.inputmethod.EditorInfoCompat
import androidx.customview.widget.ExploreByTouchHelper
import uniffi.rocx_android.AndroidClipboardData
import uniffi.rocx_android.AndroidDocumentHandle
import uniffi.rocx_android.AndroidSelectionState

/**
 * Transparent Android editor [View] hosted alongside the Compose document viewport.
 * Bridges Android IMEs (soft keyboards, CJK/Hangul, API 33+ stylus handwriting), hardware
 * keyboard shortcuts, mouse text-beam hover pointers, split-screen drag-and-drop via
 * `OnReceiveContentListener`, and `AccessibilityDelegateCompat` virtual trees.
 */
class DocumentEditableView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : View(context, attrs, defStyleAttr) {

    private var documentHandle: AndroidDocumentHandle? = null
    private var activeInputConnection: RocxInputConnection? = null
    private var attachedAccessibilityDelegate: AccessibilityDelegateCompat? = null

    /**
     * Listener invoked after IME, hardware keyboard, or drag-and-drop mutations.
     */
    var documentInputListener: DocumentInputListener? = null

    /**
     * Listener invoked when a hardware key shortcut triggers a UI action (e.g. `"ui.openFind"`).
     */
    var onUiActionRequested: ((actionId: String) -> Unit)? = null

    /**
     * Predicate determining whether screen-local coordinates `(xPx, yPx)` hover over page text
     * so `onResolvePointerIcon` can display the I-beam pointer.
     */
    var isPointOverText: ((xPx: Float, yPx: Float) -> Boolean)? = null

    private val hardwareKeyDispatcher = HardwareKeyDispatcher(
        docProvider = { documentHandle },
        onCommandExecuted = { _, contentMutated ->
            val doc = documentHandle ?: return@HardwareKeyDispatcher
            val state = runCatching { doc.selectionState() }.getOrNull() ?: return@HardwareKeyDispatcher
            activeInputConnection?.syncFromDocument(state)
            documentInputListener?.onDocumentInputUpdated(state = state, contentMutated = contentMutated)
        },
        onUiActionRequested = { actionId ->
            onUiActionRequested?.invoke(actionId)
        },
    )

    private val receiveContentListener = OnReceiveContentListener { _, payload ->
        handleReceiveContent(payload)
    }

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setAutoHandwritingEnabled(true)
        }
        ViewCompat.setOnReceiveContentListener(
            this,
            SUPPORTED_RECEIVE_MIME_TYPES,
            receiveContentListener,
        )
    }

    /**
     * Attaches or clears the active [AndroidDocumentHandle] backing this editor view.
     */
    fun attachDocument(doc: AndroidDocumentHandle?) {
        if (documentHandle === doc) return
        documentHandle = doc
        activeInputConnection = null
        val imm = context.getSystemService(InputMethodManager::class.java)
        imm?.restartInput(this)
    }

    /**
     * Attaches a TalkBack [AccessibilityDelegateCompat] (such as `DocumentAccessibilityDelegate`)
     * to this view and retains it for hover/key forwarding when backed by [ExploreByTouchHelper].
     */
    fun setDocumentAccessibilityDelegate(delegate: AccessibilityDelegateCompat?) {
        attachedAccessibilityDelegate = delegate
        ViewCompat.setAccessibilityDelegate(this, delegate)
    }

    /**
     * Requests focus and opens the soft input method if appropriate.
     */
    fun showSoftKeyboard() {
        if (!hasFocus()) {
            requestFocus()
        }
        val imm = context.getSystemService(InputMethodManager::class.java)
        imm?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
    }

    /**
     * Hides the soft input method attached to this view.
     */
    fun hideSoftKeyboard() {
        val imm = context.getSystemService(InputMethodManager::class.java)
        imm?.hideSoftInputFromWindow(windowToken, 0)
    }

    /**
     * Synchronizes updated document selection state (e.g. from tap or handle drag) to the active IME.
     */
    fun syncSelectionToIme(state: AndroidSelectionState) {
        activeInputConnection?.syncFromDocument(state)
    }

    override fun onCheckIsTextEditor(): Boolean = documentHandle != null

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        val doc = documentHandle ?: return null
        outAttrs.inputType = EditorInfo.TYPE_CLASS_TEXT or
            EditorInfo.TYPE_TEXT_FLAG_MULTI_LINE or
            EditorInfo.TYPE_TEXT_FLAG_CAP_SENTENCES or
            EditorInfo.TYPE_TEXT_FLAG_AUTO_CORRECT
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_ACTION_NONE

        val state = runCatching { doc.selectionState() }.getOrNull()
        val paraText = runCatching { doc.activeParagraphText() }.getOrNull()
        if (state != null) {
            val maxLen = paraText?.length ?: Int.MAX_VALUE
            outAttrs.initialSelStart = state.utf16Start.toInt().coerceIn(0, maxLen)
            outAttrs.initialSelEnd = state.utf16End.toInt().coerceIn(0, maxLen)
        }
        if (paraText != null) {
            EditorInfoCompat.setInitialSurroundingText(outAttrs, paraText)
        }

        val connection = RocxInputConnection(
            targetView = this,
            doc = doc,
            hardwareKeyDispatcher = hardwareKeyDispatcher,
            inputListener = documentInputListener,
        )
        activeInputConnection = connection
        return connection
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (hardwareKeyDispatcher.dispatchKeyEvent(event)) {
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val helper = attachedAccessibilityDelegate as? ExploreByTouchHelper
        if (helper != null && helper.dispatchKeyEvent(event)) {
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchHoverEvent(event: MotionEvent): Boolean {
        val helper = attachedAccessibilityDelegate as? ExploreByTouchHelper
        if (helper != null && helper.dispatchHoverEvent(event)) {
            return true
        }
        return super.dispatchHoverEvent(event)
    }

    override fun onFocusChanged(gainFocus: Boolean, direction: Int, previouslyFocusedRect: Rect?) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        val helper = attachedAccessibilityDelegate as? ExploreByTouchHelper
        helper?.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
    }

    override fun onResolvePointerIcon(event: MotionEvent, pointerIndex: Int): PointerIcon? {
        if (documentHandle != null && pointerIndex in 0 until event.pointerCount) {
            val x = event.getX(pointerIndex)
            val y = event.getY(pointerIndex)
            val overText = isPointOverText?.invoke(x, y) ?: true
            if (overText) {
                return PointerIcon.getSystemIcon(context, PointerIcon.TYPE_TEXT)
            }
        }
        return super.onResolvePointerIcon(event, pointerIndex)
    }

    private fun handleReceiveContent(payload: ContentInfoCompat): ContentInfoCompat? {
        val doc = documentHandle ?: return payload
        val split = payload.partition { item ->
            item.uri != null || item.text != null || item.htmlText != null
        }
        val accepted = split.first ?: return payload
        val clip = accepted.clip
        var anyApplied = false

        for (idx in 0 until clip.itemCount) {
            val item = clip.getItemAt(idx) ?: continue
            val uri = item.uri
            if (uri != null) {
                val mime = runCatching { context.contentResolver.getType(uri) }.getOrNull()
                if (mime?.startsWith("image/") == true) {
                    val bytes = runCatching {
                        context.contentResolver.openInputStream(uri)?.use { stream ->
                            ClipboardModeHelper.readBoundedBytesOrNull(stream)
                        }
                    }.getOrNull()
                    if (bytes != null) {
                        val filename = resolveDroppedFilename(uri, defaultName = "dropped-image.png")
                        val inserted = runCatching {
                            doc.insertImageBytes(bytes, filename, null)
                            true
                        }.getOrDefault(false)
                        if (inserted) {
                            anyApplied = true
                            continue
                        }
                    }
                }
            }

            val html = item.htmlText?.takeIf { it.isNotEmpty() }
            val plain = item.text?.toString()
                ?: if (uri == null) item.coerceToText(context)?.toString().orEmpty() else ""

            if (plain.isNotEmpty() || !html.isNullOrEmpty()) {
                val data = AndroidClipboardData(
                    plainText = plain,
                    html = html,
                    imagePng = null,
                )
                val pasted = runCatching {
                    doc.pasteClipboard(data, ClipboardModeHelper.DEFAULT)
                    true
                }.getOrDefault(false)
                if (pasted) {
                    anyApplied = true
                }
            }
        }

        if (anyApplied) {
            val state = runCatching { doc.selectionState() }.getOrNull()
            if (state != null) {
                activeInputConnection?.syncFromDocument(state)
                documentInputListener?.onDocumentInputUpdated(state = state, contentMutated = true)
            }
        }

        return split.second
    }

    private fun resolveDroppedFilename(uri: Uri, defaultName: String): String {
        val queried = runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val col = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (col >= 0) cursor.getString(col) else null
                    } else {
                        null
                    }
                }
        }.getOrNull()
        return queried?.takeIf { it.isNotBlank() }
            ?: uri.lastPathSegment?.takeIf { it.isNotBlank() }
            ?: defaultName
    }

    companion object {
        val SUPPORTED_RECEIVE_MIME_TYPES: Array<String> = arrayOf(
            "text/plain",
            "text/html",
            "image/*",
        )
    }
}
