package com.orthiclabs.rightkit.android.applock

/** When a lock that follows a screen locks, and when it asks without being tapped. */
internal class LockCycle(
    private val locked: () -> Boolean,
    private val lock: () -> Unit,
    private val ask: () -> Unit,
) {
    private var asked = false

    /** A stop while already locked (the prompt's own screen can cause one) does not make it ask again. */
    fun stopped() {
        if (!locked()) asked = false
        lock()
    }

    fun resumed() {
        if (!locked() || asked) return
        asked = true
        ask()
    }
}
