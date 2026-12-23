package com.orthiclabs.rightkit.android.unlock

import org.junit.Assert.assertEquals
import org.junit.Test

class PromptFailureTest {
    @Test
    fun onlyACancelIsACancel() {
        assertEquals(listOf(UnlockFailure.CANCELLED), UnlockFailure.values().filter { PromptFailure.isCancel(it) })
    }

    @Test
    fun onlyAMissingEnrolmentIsExplained() {
        assertEquals(
            setOf(UnlockFailure.NOT_ENROLLED, UnlockFailure.INVALIDATED),
            UnlockFailure.values().filter { PromptFailure.needsSetUp(it) }.toSet(),
        )
    }
}
