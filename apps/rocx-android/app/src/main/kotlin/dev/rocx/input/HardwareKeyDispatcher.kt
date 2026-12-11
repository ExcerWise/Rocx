package dev.rocx.input

import android.view.KeyCharacterMap
import android.view.KeyEvent
import uniffi.rocx_android.AndroidDocumentHandle
import kotlin.math.max
import kotlin.math.min

/**
 * Normalized hardware key representation expected by `AndroidDocumentHandle.handleHardwareKey`.
 */
data class MappedHardwareKey(
    val keyName: String,
    val ctrl: Boolean,
    val shift: Boolean,
    val alt: Boolean,
    val meta: Boolean,
)

/**
 * Pure Kotlin mapper converting Android `KeyEvent.KEYCODE_*` and `metaState` bitmasks into
 * Rocx `keymap` identifiers and modifier flags.
 */
object KeyCodeMapper {
    private val keyCodeNames: Map<Int, String> = buildMap {
        for (offset in 0..25) {
            val ch = ('a'.code + offset).toChar().toString()
            put(KeyEvent.KEYCODE_A + offset, ch)
        }
        for (digit in 0..9) {
            val ch = digit.toString()
            put(KeyEvent.KEYCODE_0 + digit, ch)
            put(KeyEvent.KEYCODE_NUMPAD_0 + digit, ch)
        }
        put(KeyEvent.KEYCODE_ENTER, "enter")
        put(KeyEvent.KEYCODE_NUMPAD_ENTER, "enter")
        put(KeyEvent.KEYCODE_TAB, "tab")
        put(KeyEvent.KEYCODE_ESCAPE, "escape")
        put(KeyEvent.KEYCODE_DEL, "backspace")
        put(KeyEvent.KEYCODE_FORWARD_DEL, "delete")
        put(KeyEvent.KEYCODE_DPAD_LEFT, "left")
        put(KeyEvent.KEYCODE_DPAD_RIGHT, "right")
        put(KeyEvent.KEYCODE_DPAD_UP, "up")
        put(KeyEvent.KEYCODE_DPAD_DOWN, "down")
        put(KeyEvent.KEYCODE_MOVE_HOME, "home")
        put(KeyEvent.KEYCODE_MOVE_END, "end")
        put(KeyEvent.KEYCODE_PAGE_UP, "pageup")
        put(KeyEvent.KEYCODE_PAGE_DOWN, "pagedown")
        for (fn in 1..12) {
            put(KeyEvent.KEYCODE_F1 + (fn - 1), "f$fn")
        }
        put(KeyEvent.KEYCODE_EQUALS, "=")
        put(KeyEvent.KEYCODE_MINUS, "-")
        put(KeyEvent.KEYCODE_NUMPAD_SUBTRACT, "-")
        put(KeyEvent.KEYCODE_PLUS, "+")
        put(KeyEvent.KEYCODE_NUMPAD_ADD, "+")
        put(KeyEvent.KEYCODE_LEFT_BRACKET, "[")
        put(KeyEvent.KEYCODE_RIGHT_BRACKET, "]")
        put(KeyEvent.KEYCODE_COMMA, ",")
        put(KeyEvent.KEYCODE_PERIOD, ".")
        put(KeyEvent.KEYCODE_SPACE, "space")
    }

    private val modifierOnlyKeyCodes: Set<Int> = setOf(
        KeyEvent.KEYCODE_CTRL_LEFT,
        KeyEvent.KEYCODE_CTRL_RIGHT,
        KeyEvent.KEYCODE_SHIFT_LEFT,
        KeyEvent.KEYCODE_SHIFT_RIGHT,
        KeyEvent.KEYCODE_ALT_LEFT,
        KeyEvent.KEYCODE_ALT_RIGHT,
        KeyEvent.KEYCODE_META_LEFT,
        KeyEvent.KEYCODE_META_RIGHT,
        KeyEvent.KEYCODE_CAPS_LOCK,
        KeyEvent.KEYCODE_NUM_LOCK,
        KeyEvent.KEYCODE_SCROLL_LOCK,
        KeyEvent.KEYCODE_SYM,
        KeyEvent.KEYCODE_FUNCTION,
    )

    /**
     * Returns true when [keyCode] is a standalone modifier or lock key that must not be dispatched.
     */
    fun isModifierOnlyKey(keyCode: Int): Boolean = keyCode in modifierOnlyKeyCodes

    /**
     * Maps an Android `KeyEvent.KEYCODE_*` value to a Rocx key name, or `null` if ignored/unsupported.
     */
    fun mapKeyCode(keyCode: Int): String? {
        if (isModifierOnlyKey(keyCode)) {
            return null
        }
        return keyCodeNames[keyCode]
    }

    /**
     * Maps [keyCode] and Android [metaState] flags into a [MappedHardwareKey], or `null` if ignored.
     */
    fun map(keyCode: Int, metaState: Int): MappedHardwareKey? {
        val keyName = mapKeyCode(keyCode) ?: return null
        return MappedHardwareKey(
            keyName = keyName,
            ctrl = (metaState and KeyEvent.META_CTRL_ON) != 0,
            shift = (metaState and KeyEvent.META_SHIFT_ON) != 0,
            alt = (metaState and KeyEvent.META_ALT_ON) != 0,
            meta = (metaState and KeyEvent.META_META_ON) != 0,
        )
    }

    /**
     * Returns true when [metaState] contains none of Ctrl, Alt, or Meta command modifiers.
     */
    fun hasNoCommandModifiers(metaState: Int): Boolean {
        val mask = KeyEvent.META_CTRL_ON or KeyEvent.META_ALT_ON or KeyEvent.META_META_ON
        return (metaState and mask) == 0
    }

    /**
     * Returns true when the command string returned by `handleHardwareKey` requests a UI
     * dialog, keytip overlay, or IME cancellation rather than a direct document command.
     */
    fun isUiAction(actionId: String): Boolean =
        actionId.startsWith("ui.") || actionId == "alt.keytips" || actionId == "ime.cancel"

    /**
     * Returns true when [commandId] only updates caret/selection without mutating document content.
     */
    fun isNavigationOnlyCommand(commandId: String): Boolean =
        commandId == "edit.moveCaret" || commandId == "edit.selectAll"

    /**
     * Converts a raw `KeyEvent.getUnicodeChar(...)` value into a printable string when valid,
     * rejecting control characters and dead combining accents.
     */
    fun printableTextFromUnicode(unicodeChar: Int): String? {
        if (unicodeChar <= 0) return null
        if ((unicodeChar and KeyCharacterMap.COMBINING_ACCENT) != 0) return null
        val codePoint = unicodeChar and KeyCharacterMap.COMBINING_ACCENT_MASK
        if (codePoint < 0x20 || codePoint == 0x7F || !Character.isValidCodePoint(codePoint)) {
            return null
        }
        return String(Character.toChars(codePoint))
    }
}

/**
 * Dispatches physical keyboard events and hardware shortcuts to [AndroidDocumentHandle].
 */
class HardwareKeyDispatcher(
    private val docProvider: () -> AndroidDocumentHandle?,
    private val onCommandExecuted: (commandId: String, contentMutated: Boolean) -> Unit,
    private val onUiActionRequested: (actionId: String) -> Unit,
) {
    /**
     * Processes a key event. Returns `true` if handled as a shortcut, navigation key,
     * structural key (Enter/Tab/Backspace/Delete), or printable text insertion.
     */
    fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN) {
            return false
        }
        if (KeyCodeMapper.isModifierOnlyKey(event.keyCode)) {
            return false
        }
        val doc = docProvider() ?: return false

        val mapped = KeyCodeMapper.map(event.keyCode, event.metaState)
        if (mapped != null) {
            val executed = runCatching {
                doc.handleHardwareKey(
                    keyName = mapped.keyName,
                    ctrl = mapped.ctrl,
                    shift = mapped.shift,
                    alt = mapped.alt,
                    meta = mapped.meta,
                )
            }.getOrNull()

            if (executed != null) {
                if (KeyCodeMapper.isUiAction(executed)) {
                    onUiActionRequested(executed)
                } else {
                    onCommandExecuted(executed, !KeyCodeMapper.isNavigationOnlyCommand(executed))
                }
                return true
            }
        }

        if (KeyCodeMapper.hasNoCommandModifiers(event.metaState)) {
            val printable = KeyCodeMapper.printableTextFromUnicode(event.getUnicodeChar(event.metaState))
            if (printable != null) {
                return runCatching {
                    val state = doc.selectionState()
                    val lo = min(state.utf16Start.toInt(), state.utf16End.toInt())
                    val hi = max(state.utf16Start.toInt(), state.utf16End.toInt())
                    doc.imeReplaceRange(lo.toUInt(), hi.toUInt(), printable)
                    onCommandExecuted("edit.insertText", true)
                    true
                }.getOrDefault(false)
            }
        }

        return false
    }
}
