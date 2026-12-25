package com.orthiclabs.rightkit.android

import org.junit.Assert.assertEquals
import org.junit.Test

class BridgeStartTest {
    private fun logged(init: () -> Unit): List<String> {
        val lines = mutableListOf<String>()
        startBridge(init, { lines.add(it) }, "no library")
        return lines
    }

    @Test
    fun aStartedBridgeLogsNothing() {
        assertEquals(emptyList<String>(), logged { })
    }

    @Test
    fun aFailedInitIsLoggedByCodeAndDoesNotThrow() {
        assertEquals(listOf("native bridge init failed, code 4"), logged { throw RightKit.InitException(4) })
    }

    @Test
    fun aMissingLibraryIsLoggedAndDoesNotThrow() {
        assertEquals(listOf("no library"), logged { throw UnsatisfiedLinkError("x") })
    }
}
