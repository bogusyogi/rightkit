package com.orthiclabs.rightkit.android.mesh

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatThreadStateTest {
    @Test
    fun aFailureComesBeforeTheReceipt() {
        val state = ChatThreadState(receipt = SendReceipt.Refused, failure = "failed")
        assertEquals("failed", state.status { "receipt" })
        assertTrue(state.statusIsError)
    }

    @Test
    fun onlyARefusedReceiptReadsAsAnError() {
        assertTrue(ChatThreadState(receipt = SendReceipt.Refused).statusIsError)
        assertFalse(ChatThreadState(receipt = SendReceipt.Unsupported).statusIsError)
        assertEquals("receipt", ChatThreadState(receipt = SendReceipt.Unsupported).status { "receipt" })
        assertNull(ChatThreadState().status { "receipt" })
    }
}
