package com.orthiclabs.rightkit.android.applock

import android.content.Context
import androidx.fragment.app.FragmentActivity

/** Whether the lock is on, released, and whether the last prompt failed. */
public data class AppLockState(
    public val enabled: Boolean,
    public val unlocked: Boolean,
    public val failed: Boolean = false,
) {
    public val locked: Boolean get() = enabled && !unlocked
}

/**
 * The lock state over an [AppLockGate]. Use it from the main thread; [onState] is called on every change.
 *
 * [preferencesName] and [enabledKey] are the host's own preference file and key, [promptTitle] the title of
 * the unlock prompt.
 */
public class AppLockController(
    context: Context,
    preferencesName: String,
    enabledKey: String,
    private val promptTitle: String,
    private val onState: (AppLockState) -> Unit,
) {
    private val gate = AppLockGate(context, preferencesName, enabledKey)

    public var state: AppLockState = gate.storedEnabled().let { AppLockState(enabled = it, unlocked = !it) }
        private set(value) {
            field = value
            onState(value)
        }

    public fun enable(on: Boolean) {
        state = state.copy(enabled = on)
        gate.storeEnabled(on)
        state = state.copy(unlocked = true)
    }

    public fun lock() { if (state.enabled) state = state.copy(unlocked = false) }

    public fun unlock(activity: FragmentActivity) {
        if (!state.enabled) { state = state.copy(unlocked = true); return }
        val released = gate.unlock(
            activity,
            promptTitle,
            onSucceeded = { state = state.copy(failed = false, unlocked = true) },
            onFailed = { state = state.copy(failed = true) },
        )
        if (released) state = state.copy(unlocked = true)
    }
}
