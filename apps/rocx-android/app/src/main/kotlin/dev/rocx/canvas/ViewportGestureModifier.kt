package dev.rocx.canvas

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.isCtrlPressed
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.isShiftPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.unit.Velocity
import kotlin.math.abs
import kotlin.math.hypot

/**
 * Pure Kotlin multi-tap sequence tracker (single, double, triple tap) supporting
 * `tapSelect(tapCount = 1..3)` without introducing single-tap latency.
 */
class TapSequenceTracker(
    private val timeoutMs: Long = 350L,
    private val maxDistancePx: Float = 48f,
) {
    private var lastTapUptimeMs: Long = Long.MIN_VALUE
    private var lastTapX: Float = 0f
    private var lastTapY: Float = 0f
    private var currentCount: Int = 0

    fun registerTap(uptimeMs: Long, xPx: Float, yPx: Float): Int {
        val withinTime = lastTapUptimeMs != Long.MIN_VALUE &&
            uptimeMs >= lastTapUptimeMs &&
            (uptimeMs - lastTapUptimeMs) <= timeoutMs
        val distance = hypot((xPx - lastTapX).toDouble(), (yPx - lastTapY).toDouble()).toFloat()
        val withinDistance = distance <= maxDistancePx

        currentCount = if (withinTime && withinDistance) {
            (currentCount % 3) + 1
        } else {
            1
        }
        lastTapUptimeMs = uptimeMs
        lastTapX = xPx
        lastTapY = yPx
        return currentCount
    }

    fun reset() {
        lastTapUptimeMs = Long.MIN_VALUE
        currentCount = 0
    }
}

/**
 * Attaches touch pinch-to-zoom, single-finger drag/fling pan, single/double/triple tap hit-test,
 * long-press and mouse secondary-click context menu triggers, and mouse-wheel vertical/horizontal
 * scroll plus `Ctrl+scroll` zoom to the document canvas.
 */
fun Modifier.viewportGestures(
    onPan: (deltaPx: Offset) -> Unit,
    onFling: (velocityPxPerSec: Velocity) -> Unit,
    onCancelFling: () -> Unit,
    onPinchStart: () -> Unit,
    onPinchZoom: (zoomFactor: Float, centroidPx: Offset) -> Unit,
    onPinchEnd: () -> Unit,
    onWheelScroll: (scrollDelta: Offset) -> Unit,
    onWheelZoom: (zoomDeltaY: Float, pointerPx: Offset) -> Unit,
    onTap: (positionPx: Offset, tapCount: Int, extendSelection: Boolean) -> Unit,
    onLongPress: (positionPx: Offset) -> Unit = {},
    onSecondaryClick: (positionPx: Offset) -> Unit = {},
): Modifier = this
    .pointerInput(Unit) {
        val tapTracker = TapSequenceTracker(
            timeoutMs = viewConfiguration.doubleTapTimeoutMillis,
            maxDistancePx = viewConfiguration.touchSlop * 2.5f,
        )
        awaitEachGesture {
            val firstDown = awaitFirstDown(requireUnconsumed = true)
            onCancelFling()

            if (currentEvent.buttons.isSecondaryPressed) {
                firstDown.consume()
                tapTracker.reset()
                while (true) {
                    val event = awaitPointerEvent()
                    val pressed = event.changes.filter { it.pressed }
                    event.changes.forEach { it.consume() }
                    if (pressed.isEmpty()) break
                }
                onSecondaryClick(firstDown.position)
                return@awaitEachGesture
            }

            val velocityTracker = VelocityTracker()
            var isPinching = false
            var movedPastSlop = false
            var longPressed = false
            var totalDragDistance = 0f
            var lastSinglePos = firstDown.position
            var shiftPressed = currentEvent.keyboardModifiers.isShiftPressed
            var lastEventUptimeMs = firstDown.uptimeMillis
            val touchSlop = viewConfiguration.touchSlop
            val longPressTimeoutMs = viewConfiguration.longPressTimeoutMillis

            velocityTracker.addPosition(firstDown.uptimeMillis, firstDown.position)

            while (true) {
                val event = if (!movedPastSlop && !longPressed && !isPinching) {
                    val elapsed = (lastEventUptimeMs - firstDown.uptimeMillis).coerceAtLeast(0L)
                    val remaining = (longPressTimeoutMs - elapsed).coerceAtLeast(1L)
                    val timedEvent = withTimeoutOrNull(remaining) {
                        awaitPointerEvent()
                    }
                    if (timedEvent == null) {
                        longPressed = true
                        tapTracker.reset()
                        onLongPress(lastSinglePos)
                        continue
                    }
                    lastEventUptimeMs = timedEvent.changes.firstOrNull()?.uptimeMillis ?: lastEventUptimeMs
                    timedEvent
                } else {
                    awaitPointerEvent()
                }

                shiftPressed = shiftPressed || event.keyboardModifiers.isShiftPressed
                val pressedChanges = event.changes.filter { it.pressed }
                if (pressedChanges.isEmpty()) {
                    break
                }

                if (longPressed) {
                    pressedChanges.forEach { it.consume() }
                    continue
                }

                if (pressedChanges.size >= 2) {
                    if (!isPinching) {
                        isPinching = true
                        movedPastSlop = true
                        tapTracker.reset()
                        onPinchStart()
                    }
                    val zoomChange = event.calculateZoom()
                    val panChange = event.calculatePan()
                    val centroid = event.calculateCentroid(useCurrent = true)
                    if (zoomChange != 1f && centroid != Offset.Unspecified) {
                        onPinchZoom(zoomChange, centroid)
                    }
                    if (panChange != Offset.Zero) {
                        onPan(panChange)
                    }
                    pressedChanges.forEach { if (it.positionChanged()) it.consume() }
                } else {
                    if (isPinching) {
                        isPinching = false
                        onPinchEnd()
                    }
                    val change = pressedChanges.first()
                    lastSinglePos = change.position
                    val delta = change.position - change.previousPosition
                    totalDragDistance += abs(delta.x) + abs(delta.y)
                    if (!movedPastSlop && totalDragDistance > touchSlop) {
                        movedPastSlop = true
                        tapTracker.reset()
                    }
                    if (movedPastSlop && delta != Offset.Zero) {
                        onPan(delta)
                        velocityTracker.addPosition(change.uptimeMillis, change.position)
                        change.consume()
                    }
                }
            }

            if (isPinching) {
                onPinchEnd()
            } else if (longPressed) {
                // Already handled long press while pointer was held down.
            } else if (movedPastSlop) {
                val velocity = velocityTracker.calculateVelocity()
                if (abs(velocity.x) > 40f || abs(velocity.y) > 40f) {
                    onFling(velocity)
                }
            } else {
                val tapCount = tapTracker.registerTap(
                    uptimeMs = firstDown.uptimeMillis,
                    xPx = firstDown.position.x,
                    yPx = firstDown.position.y,
                )
                onTap(firstDown.position, tapCount, shiftPressed)
            }
        }
    }
    .pointerInput(Unit) {
        awaitPointerEventScope {
            while (true) {
                val event = awaitPointerEvent()
                if (event.type == PointerEventType.Scroll) {
                    val first = event.changes.firstOrNull() ?: continue
                    val delta = first.scrollDelta
                    if (delta == Offset.Zero) continue
                    if (event.keyboardModifiers.isCtrlPressed) {
                        onWheelZoom(delta.y, first.position)
                    } else {
                        onWheelScroll(delta)
                    }
                    event.changes.forEach { it.consume() }
                }
            }
        }
    }
