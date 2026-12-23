package com.orthiclabs.rightkit.android.autofill

import com.orthiclabs.rightkit.android.provider.NativeCall
import com.orthiclabs.rightkit.android.unlock.OperationThreads
import com.orthiclabs.rightkit.android.unlock.UnlockDevice
import com.orthiclabs.rightkit.android.unlock.UnlockFailure
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

private class KeyDevice(val key: ByteArray) : UnlockDevice<Any> {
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
        onKey(key)
    }

    override fun enroll(
        activity: Any,
        rootKey: ByteArray,
        title: String,
        negative: String,
        onDone: () -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        throw AssertionError("filling never enrols")
    }
}

private class RecordingScreen : FillScreen {
    val events = mutableListOf<String>()
    var pick: ((Int) -> Unit)? = null
    var dismiss: (() -> Unit)? = null

    override fun choose(logins: List<LoginChoice>, onPick: (Int) -> Unit, onCancel: () -> Unit) {
        events += "choose ${logins.joinToString { it.id }}"
        pick = onPick
        dismiss = onCancel
    }

    override fun fill(username: String, password: String) {
        events += "fill $username"
    }

    override fun noLogin() {
        events += "none"
    }

    override fun cancel() {
        events += "cancel"
    }
}

class FillControllerTest {
    private val key = ByteArray(32) { 1 }
    private val wiped = ByteArray(32)
    private val screen = RecordingScreen()
    private val revealed = mutableListOf<String>()
    private val good = "{\"ok\":true,\"username\":\"user\",\"password\":\"synthetic\"}"
    private val two = "{\"ok\":true,\"logins\":[{\"id\":\"a\"},{\"id\":\"b\"}]}"

    private fun controller(
        listed: String?,
        answer: String? = good,
        worker: Executor = Executor { it.run() },
        gone: Boolean = false,
        onList: () -> Unit = {},
    ): FillController<Any> =
        FillController(
            device = KeyDevice(key),
            activity = Any(),
            threads = OperationThreads(worker, { it() }, { gone }),
            list = {
                onList()
                NativeCall.of(listed)
            },
            reveal = { _, id ->
                revealed += id
                NativeCall.of(answer)
            },
            screen = screen,
        ).also { it.start("title", "cancel") { throw AssertionError("no failure expected") } }

    @Test
    fun aThrowingListWipes() {
        assertThrows(IllegalStateException::class.java) {
            controller(two, onList = { throw IllegalStateException("list") })
        }
        assertEquals(emptyList<String>(), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aRejectedListWipes() {
        controller(two, worker = Executor { throw RejectedExecutionException() })
        assertEquals(emptyList<String>(), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aRejectedRevealWipes() {
        var accepted = 0
        controller(
            "{\"ok\":true,\"logins\":[{\"id\":\"a\"}]}",
            worker = Executor { if (accepted++ == 0) it.run() else throw RejectedExecutionException() },
        )
        assertEquals(emptyList<String>(), revealed)
        assertEquals(emptyList<String>(), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aFinishingActivityWipesWhenTheListReturns() {
        controller(two, gone = true)
        assertEquals(emptyList<String>(), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aRefusedListCancelsAndWipes() {
        controller("{\"ok\":false,\"logins\":[{\"id\":\"a\"}]}")
        assertEquals(listOf("cancel"), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun noLoginSaysSoAndWipes() {
        controller("{\"ok\":true,\"logins\":[]}")
        assertEquals(listOf("none", "cancel"), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun oneLoginIsRevealedAndTheKeyWiped() {
        controller("{\"ok\":true,\"logins\":[{\"id\":\"a\"}]}")
        assertEquals(listOf("fill user"), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aRefusedRevealFillsNothing() {
        controller("{\"ok\":true,\"logins\":[{\"id\":\"a\"}]}", "{\"ok\":false,\"username\":\"u\",\"password\":\"p\"}")
        assertEquals(listOf("cancel"), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aChoiceIsRevealedOnce() {
        controller(two)
        screen.pick?.invoke(1)
        screen.pick?.invoke(0)
        screen.dismiss?.invoke()
        assertEquals(listOf("b"), revealed)
        assertEquals(listOf("choose a, b", "fill user"), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun aDismissedChooserWipes() {
        controller(two)
        screen.dismiss?.invoke()
        assertEquals(listOf("choose a, b", "cancel"), screen.events)
        assertArrayEquals(wiped, key)
    }

    @Test
    fun closingWhileTheChooserIsOpenWipesAndNothingIsRevealedAfter() {
        val flow = controller(two)
        flow.close()
        screen.pick?.invoke(0)
        assertEquals(emptyList<String>(), revealed)
        assertArrayEquals(wiped, key)
    }
}
