package com.orthiclabs.rightkit.android.autofill

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertNotNull
import org.junit.Test

class PendingSaveTest {
    private var clock = 1_000L
    private val slot = PendingSaveSlot(now = { clock })

    private fun putLogin(password: String = "pw") = slot.put("{}", "example.com", "ada", password)

    @Test
    fun takeReturnsTheLoginOnce() {
        putLogin()
        assertEquals("pw", requireNotNull(slot.take()).password)
        assertNull(slot.take())
    }

    @Test
    fun takeWithNothingPutReturnsNothing() {
        assertNull(slot.take())
    }

    @Test
    fun aLoginJustBeforeItsTimeLimitIsReturned() {
        putLogin()
        clock += PendingSaveSlot.DEFAULT_TTL_MS - 1
        assertNotNull(slot.take())
    }

    @Test
    fun aLoginAtItsTimeLimitIsDroppedNotReturned() {
        putLogin()
        clock += PendingSaveSlot.DEFAULT_TTL_MS
        assertNull(slot.take())
        // The expired login is gone, not kept for a later take.
        clock -= PendingSaveSlot.DEFAULT_TTL_MS
        assertNull(slot.take())
    }

    @Test
    fun aLaterPutReplacesTheEarlierLogin() {
        putLogin(password = "first")
        putLogin(password = "second")
        assertEquals("second", requireNotNull(slot.take()).password)
    }

    @Test
    fun theTimeLimitIsTwoMinutes() {
        assertEquals(120_000L, PendingSaveSlot.DEFAULT_TTL_MS)
    }
}
