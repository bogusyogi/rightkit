package com.orthiclabs.rightkit.android.unlock

import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

private class ScriptedDevice(val key: ByteArray, val failure: UnlockFailure?) : UnlockDevice<Any> {
    override fun isEnrolled(): Boolean = true
    override fun canAuthenticate(): Boolean = true
    override fun unlock(
        activity: Any,
        title: String,
        subtitle: String?,
        negative: String,
        onKey: (ByteArray) -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        if (failure == null) onKey(key) else onFailure(failure)
    }

    override fun enroll(
        activity: Any,
        rootKey: ByteArray,
        title: String,
        negative: String,
        onDone: () -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        throw AssertionError("an operation never enrols")
    }
}

class VerifiedRunnerTest {
    private val key = ByteArray(32) { 1 }
    private val wiped = ByteArray(32)
    private val events = mutableListOf<String>()

    private fun run(
        failure: UnlockFailure? = null,
        worker: Executor = Executor { it.run() },
        gone: Boolean = false,
    ) {
        VerifiedRunner(ScriptedDevice(key, failure), Any(), OperationThreads(worker, { it() }, { gone })).run(
            title = "title",
            subtitle = null,
            negative = "cancel",
            call = {
                events += "call ${it[0]}"
                "answer"
            },
            onResult = { events += "$it ${key[0]}" },
            onFailure = { events += it.name },
        )
    }

    @Test
    fun theKeyIsWipedBeforeTheAnswerIsDelivered() {
        run()
        assertEquals(listOf("call 1", "answer 0"), events)
    }

    @Test
    fun aFailedVerificationMakesNoCall() {
        run(failure = UnlockFailure.CANCELLED)
        assertEquals(listOf("CANCELLED"), events)
    }

    @Test
    fun aShutDownWorkerStillWipes() {
        run(worker = { throw RejectedExecutionException() })
        assertEquals(emptyList<String>(), events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aFinishingActivityGetsNoAnswer() {
        run(gone = true)
        assertEquals(listOf("call 1"), events)
        assertArrayEquals(wiped, key)
    }
}
