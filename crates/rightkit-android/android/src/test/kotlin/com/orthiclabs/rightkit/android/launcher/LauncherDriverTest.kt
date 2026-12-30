package com.orthiclabs.rightkit.android.launcher

import com.orthiclabs.rightkit.android.unlock.UnlockDevice
import com.orthiclabs.rightkit.android.unlock.UnlockFailure
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

private fun answer(mode: String, effect: String? = null): JSONObject =
    JSONObject().put("ok", true).put("mode", mode).put("epoch", 4).put("effect", effect ?: JSONObject.NULL)

/** The native screen state, scripted: what it decides is tested where it lives, in Rust. */
private class ScriptedCore(var key: ByteArray? = null) : LauncherCore {
    val events = mutableListOf<JSONObject>()
    var maySeal = true
    var created = true
    var opened = 0

    override fun event(eventJson: String): JSONObject {
        val event = JSONObject(eventJson)
        events.add(event)
        val seal = event.getString("event") == "seal_requested" && maySeal
        return answer("locked", if (seal) "seal" else null)
    }

    override fun submit(formJson: String, accountPassword: String, password: String, confirmation: String): JSONObject =
        answer(if (created) "enrol" else "create", if (created) "enrol" else null)

    override fun open(rootKey: ByteArray, contextJson: String): JSONObject {
        opened++
        return answer("unlocked")
    }

    override fun enrol(password: String, contextJson: String): ByteArray? = key

    fun names(): List<String> = events.map { it.getString("event") }
}

private class FakeDevice : UnlockDevice<Any> {
    var deliverKey: ((ByteArray) -> Unit)? = null
    var deliverUnlockFailure: ((UnlockFailure) -> Unit)? = null
    var sealed: ByteArray? = null
    var deliverDone: (() -> Unit)? = null
    var deliverEnrolFailure: ((UnlockFailure) -> Unit)? = null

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
        deliverKey = onKey
        deliverUnlockFailure = onFailure
    }

    override fun enroll(
        activity: Any,
        rootKey: ByteArray,
        title: String,
        negative: String,
        onDone: () -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        sealed = rootKey
        deliverDone = onDone
        deliverEnrolFailure = onFailure
    }
}

private class FakeHost : LauncherHost<Any> {
    override val activity: Any = Any()
    override var gone: Boolean = false

    override fun runOnMain(block: () -> Unit) = block()

    override fun stateChanged() = Unit
}

private class Worker : Executor {
    var shutDown = false

    override fun execute(command: Runnable) {
        if (shutDown) throw RejectedExecutionException()
        command.run()
    }
}

private class Rig(key: ByteArray? = null) {
    val device = FakeDevice()
    val host = FakeHost()
    val core = ScriptedCore(key)
    val worker = Worker()
    val driver = LauncherDriver(device, host, UnlockPrompts("unlock", "enrol", "cancel"), core, worker)

    init {
        driver.start(libraryMatches = true)
    }
}

private fun key() = ByteArray(32) { 5 }

private fun ByteArray.isWiped(): Boolean = all { it == 0.toByte() }

private val FORM = CreateForm("pat@example.com", "account", false, "", "master", "master")

class LauncherDriverTest {
    @Test
    fun aMismatchedLibraryIsNeverCalled() {
        val core = ScriptedCore()
        val driver = LauncherDriver(FakeDevice(), FakeHost(), UnlockPrompts("u", "e", "c"), core, Worker())
        driver.start(libraryMatches = false)
        driver.lock()
        assertEquals(LauncherMode.BROKEN, driver.view.mode)
        assertTrue(core.events.isEmpty())
    }

    @Test
    fun theUnlockKeyIsWipedOnceTheListIsRead() {
        val rig = Rig()
        rig.driver.startUnlock()
        val key = key()
        rig.device.deliverKey?.invoke(key)
        assertEquals(LauncherMode.UNLOCKED, rig.driver.view.mode)
        assertTrue(key.isWiped())
    }

    @Test
    fun aKeyTheShutDownWorkerRefusesIsWipedAndNotRead() {
        val rig = Rig()
        rig.driver.startUnlock()
        rig.worker.shutDown = true
        val key = key()
        rig.device.deliverKey?.invoke(key)
        assertTrue(key.isWiped())
        assertEquals(0, rig.core.opened)
    }

    @Test
    fun aFailedPromptIsReportedByName() {
        val rig = Rig()
        rig.driver.startUnlock()
        rig.device.deliverUnlockFailure?.invoke(UnlockFailure.NOT_ENROLLED)
        assertEquals("not_enrolled", rig.core.events.last().getString("failure"))
    }

    @Test
    fun anEnrolmentKeyIsSealedThenWiped() {
        val key = key()
        val rig = Rig(key)
        rig.driver.submitEnrol("master")
        assertSame(key, rig.device.sealed)
        rig.device.deliverDone?.invoke()
        assertTrue(key.isWiped())
        assertEquals("sealed", rig.core.names().last())
    }

    @Test
    fun aCancelledEnrolmentWipesTheKey() {
        val key = key()
        val rig = Rig(key)
        rig.driver.submitEnrol("master")
        rig.device.deliverEnrolFailure?.invoke(UnlockFailure.CANCELLED)
        assertTrue(key.isWiped())
        assertEquals("cancelled", rig.core.events.last().getString("failure"))
    }

    @Test
    fun aKeyTheCoreRefusesToSealIsWipedAndNotSealed() {
        val key = key()
        val rig = Rig(key)
        rig.core.maySeal = false
        rig.driver.submitEnrol("master")
        assertNull(rig.device.sealed)
        assertTrue(key.isWiped())
    }

    @Test
    fun aKeyThatArrivesAfterTheHostIsGoneIsWipedAndNotSealed() {
        val key = key()
        val rig = Rig(key)
        rig.host.gone = true
        rig.driver.submitEnrol("master")
        assertNull(rig.device.sealed)
        assertTrue(key.isWiped())
    }

    @Test
    fun aMadeVaultGoesStraightToSealing() {
        val key = key()
        val rig = Rig(key)
        rig.driver.submitCreate(FORM)
        assertSame(key, rig.device.sealed)
    }

    @Test
    fun aRefusedCreationAsksForNoKey() {
        val rig = Rig(key())
        rig.core.created = false
        rig.driver.submitCreate(FORM)
        assertNull(rig.device.sealed)
        assertEquals(LauncherMode.CREATE, rig.driver.view.mode)
    }
}
