package com.orthiclabs.rightkit.android.applock

import android.content.Context
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner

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

    /**
     * Ties the lock to [activity]: it locks when the activity stops, and asks without being tapped once for
     * each time it locks, when the activity is next in front. Call it once, from `onCreate`.
     */
    public fun follow(activity: FragmentActivity) {
        val cycle = LockCycle(locked = { state.locked }, lock = ::lock, ask = { unlock(activity) })
        activity.lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onResume(owner: LifecycleOwner) = cycle.resumed()
            override fun onStop(owner: LifecycleOwner) = cycle.stopped()
        })
    }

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
