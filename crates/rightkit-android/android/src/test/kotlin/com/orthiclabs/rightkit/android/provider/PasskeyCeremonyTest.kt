package com.orthiclabs.rightkit.android.provider

import com.orthiclabs.rightkit.android.unlock.OperationThreads
import java.util.concurrent.Executor
import org.junit.Assert.assertEquals
import org.junit.Test

class PasskeyCeremonyTest {
    private val events = mutableListOf<String>()

    private fun run(callerJson: String?, answer: String?, verified: Boolean = true) {
        PasskeyCeremony.run(
            threads = OperationThreads(Executor { it.run() }, { it() }, { false }),
            prepare = {
                events += "prepare"
                callerJson
            },
            verify = { call, onAnswer ->
                events += "verify"
                if (verified) onAnswer(call(ByteArray(32)))
            },
            sign = { _, caller, proof ->
                events += "sign $caller $proof"
                NativeCall.of(answer)
            },
            deliver = { events += "deliver $it" },
            unknown = { events += "unknown" },
        )
    }

    @Test
    fun aVerifiedPersonSignsOnceWithTheProofAndTheResponseIsDelivered() {
        run("caller", """{"ok":true,"response_json":"response"}""")
        assertEquals(listOf("prepare", "verify", "sign caller 1", "deliver response"), events)
    }

    @Test
    fun aRefusedCallerIsNeverPrompted() {
        run(null, null)
        assertEquals(listOf("prepare", "unknown"), events)
    }

    @Test
    fun aRefusedOrEmptyAnswerDeliversNothing() {
        run("caller", """{"ok":false,"error":"not_verified","response_json":"response"}""")
        run("caller", """{"ok":true}""")
        assertEquals(2, events.count { it == "unknown" })
        assertEquals(0, events.count { it.startsWith("deliver") })
    }

    @Test
    fun nothingIsSignedWithoutVerification() {
        run("caller", """{"ok":true,"response_json":"response"}""", verified = false)
        assertEquals(listOf("prepare", "verify"), events)
    }
}
