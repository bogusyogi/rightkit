package com.orthiclabs.rightkit.android.applock

import org.junit.Assert.assertEquals
import org.junit.Test

class LockCycleTest {
    private var locked = false
    private val events = mutableListOf<String>()
    private val cycle = LockCycle(
        locked = { locked },
        lock = { locked = true; events += "lock" },
        ask = { events += "ask" },
    )

    @Test
    fun asksOnceForEachLock() {
        cycle.resumed()
        cycle.stopped()
        cycle.resumed()
        cycle.resumed()
        assertEquals(listOf("lock", "ask"), events)
    }

    @Test
    fun aStopWhileLockedDoesNotAskAgain() {
        locked = true
        cycle.resumed()
        cycle.stopped()
        cycle.resumed()
        assertEquals(listOf("ask", "lock"), events)
    }

    @Test
    fun asksAgainAfterAnUnlockAndAnotherStop() {
        locked = true
        cycle.resumed()
        locked = false
        cycle.stopped()
        cycle.resumed()
        assertEquals(listOf("ask", "lock", "ask"), events)
    }
}
