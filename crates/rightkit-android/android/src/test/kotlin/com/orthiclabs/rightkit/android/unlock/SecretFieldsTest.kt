package com.orthiclabs.rightkit.android.unlock

import org.junit.Assert.assertEquals
import org.junit.Test

class SecretFieldsTest {
    @Test
    fun theTextIsReadBeforeTheFieldIsCleared() {
        var typed = "synthetic-password"
        assertEquals("synthetic-password", SecretFields.take({ typed }, { typed = "" }))
        assertEquals("", typed)
    }

    @Test
    fun noFieldReadsAsEmpty() {
        assertEquals("", SecretFields.take(null))
    }
}
