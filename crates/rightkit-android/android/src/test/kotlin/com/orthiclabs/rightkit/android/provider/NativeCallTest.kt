package com.orthiclabs.rightkit.android.provider

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeCallTest {
    @Test
    fun aMissingOrUnreadableAnswerIsARefusal() {
        for (text in listOf(null, "", "not json", "[]", "{}", "{\"rp_id\":\"example.com\"}")) {
            val answer = NativeCall.of(text)
            assertFalse(answer.ok)
            assertNull(answer.okText("rp_id"))
        }
        assertEquals("native_failure", NativeCall.of(null).error)
    }

    @Test
    fun aSuccessGivesItsFields() {
        val answer = NativeCall.of("{\"ok\":true,\"rp_id\":\"example.com\",\"none\":null}")
        assertTrue(answer.ok)
        assertEquals("example.com", answer.okText("rp_id"))
        assertNull(answer.text("none"))
        assertNull(answer.text("absent"))
    }

    @Test
    fun aMissingLibraryIsARefusal() {
        val answer = NativeCall.guarded { throw UnsatisfiedLinkError("missing") }
        assertFalse(answer.ok)
        assertEquals("native_failure", answer.error)
        assertNull(NativeCall.linked<ByteArray> { throw UnsatisfiedLinkError("missing") })
    }

    @Test
    fun onlyTheExpectedAbiOfAPresentLibraryMatches() {
        assertTrue(NativeCall.abiMatches(2) { 2 })
        assertFalse(NativeCall.abiMatches(2) { 1 })
        assertFalse(NativeCall.abiMatches(2) { throw UnsatisfiedLinkError("missing") })
    }
}
