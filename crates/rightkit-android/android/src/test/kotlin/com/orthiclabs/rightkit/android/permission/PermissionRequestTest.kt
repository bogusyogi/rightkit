package com.orthiclabs.rightkit.android.permission

import org.junit.Assert.assertEquals
import org.junit.Test

class PermissionRequestTest {
    private var launched = 0
    private val states = mutableListOf<PermissionState>()

    private fun request(held: Boolean) =
        PermissionRequest(held = held, launch = { launched++ }, release = {}, onState = { states += it })

    @Test
    fun asksOnlyWhenThePermissionIsMissing() {
        request(held = true).askIfMissing()
        assertEquals(0, launched)
        request(held = false).askIfMissing()
        assertEquals(1, launched)
    }

    @Test
    fun aRefusalIsKeptUntilTheNextAnswer() {
        val request = request(held = false)
        assertEquals(PermissionState(granted = false), request.state)
        request.answered(false)
        request.answered(true)
        assertEquals(
            listOf(PermissionState(granted = false, denied = true), PermissionState(granted = true)),
            states,
        )
    }
}
