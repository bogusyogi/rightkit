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
    fun aSecondScreenDoesNotTakeTheFirstOnesAnswer() {
        // What the platform registry keeps: one callback for each key, the last registered.
        val callbacks = mutableMapOf<String, (Boolean) -> Unit>()
        val asked = mutableListOf<String>()
        fun screen(caller: String, onState: (PermissionState) -> Unit) =
            PermissionRequest.register(false, "camera", caller, onState) { key, answer ->
                callbacks[key] = answer
                PermissionRequest.Launcher(launch = { asked += key }, release = { callbacks.remove(key) })
            }
        val first = screen("first") {}
        val second = screen("second") {}

        first.ask()
        second.close()
        callbacks.getValue(asked.single())(true)

        assertEquals(PermissionState(granted = true), first.state)
        assertEquals(PermissionState(granted = false), second.state)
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
