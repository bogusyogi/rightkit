package com.orthiclabs.rightkit.android.dictation

import org.junit.Assert.assertEquals
import org.junit.Test

class PcmRecorderTest {
    @Test
    fun aRefusedFrameEndsCaptureAndKeepsWhatWasAccepted() {
        val kept = mutableListOf<Short>()
        var reads = 0
        val failure = pumpFrames(2, { true }, { it[0] = (reads++).toShort(); 1 }) {
            check(kept.size < 3) { "session too long" }
            kept.add(it[0])
        }
        assertEquals("session too long", failure?.message)
        assertEquals(listOf<Short>(0, 1, 2), kept)
        assertEquals(4, reads)
    }
}
