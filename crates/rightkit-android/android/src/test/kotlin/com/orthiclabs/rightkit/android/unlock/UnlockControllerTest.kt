package com.orthiclabs.rightkit.android.unlock

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

private val PROMPTS = UnlockPrompts(unlockTitle = "unlock", enrolTitle = "enrol", negative = "cancel")

/** Records what the controller asks of the device, and lets a test deliver the callbacks. */
private class FakeDevice(var enrolled: Boolean) : UnlockDevice<Any> {
    var deliverKey: ((ByteArray) -> Unit)? = null
    var deliverUnlockFailure: ((UnlockFailure) -> Unit)? = null
    var sealedRoot: ByteArray? = null
    var deliverDone: (() -> Unit)? = null
    var deliverEnrolFailure: ((UnlockFailure) -> Unit)? = null

    override fun isEnrolled(): Boolean = enrolled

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
        sealedRoot = rootKey
        deliverDone = onDone
        deliverEnrolFailure = onFailure
    }
}

private class FakeHost : UnlockHost<Any> {
    override val activity: Any = Any()
    override var gone: Boolean = false
    var changes = 0

    override fun runOnMain(block: () -> Unit) = block()

    override fun stateChanged() {
        changes++
    }
}

/** Holds each background task until the test runs it, so a lock can land between the two. */
private class QueueExecutor : Executor {
    private val tasks = ArrayDeque<Runnable>()
    var shutDown = false

    override fun execute(command: Runnable) {
        if (shutDown) throw RejectedExecutionException()
        tasks.addLast(command)
    }

    fun runAll() {
        while (tasks.isNotEmpty()) tasks.removeFirst().run()
    }
}

private class Rig(
    enrolled: Boolean = true,
    answer: JSONObject? = JSONObject(),
    root: ByteArray? = null,
) {
    val device = FakeDevice(enrolled)
    val host = FakeHost()
    val worker = QueueExecutor()
    val readKeys = mutableListOf<ByteArray>()
    var enrolAttempts = 0
    val controller: UnlockController<Any> = UnlockController(
        device = device,
        host = host,
        prompts = PROMPTS,
        readAnswer = { key ->
            readKeys.add(key)
            answer
        },
        enrolRootKey = { _, _ ->
            enrolAttempts++
            root
        },
        worker = worker,
    )
}

private fun ByteArray.isWiped(): Boolean = all { it == 0.toByte() }

class UnlockControllerTest {
    @Test
    fun withoutEnrolmentTheFirstScreenIsEnrolment() {
        val rig = Rig(enrolled = false)
        rig.controller.start(libraryMatches = true)
        assertEquals(UnlockMode.ENROL, rig.controller.mode)
    }

    @Test
    fun aMismatchedLibraryStaysBrokenAndLockDoesNothing() {
        val rig = Rig()
        rig.controller.start(libraryMatches = false)
        rig.controller.lock()
        assertEquals(UnlockMode.BROKEN, rig.controller.mode)
    }

    @Test
    fun aListReadUnlocksWhenNothingWasLocked() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        val key = ByteArray(32) { 1 }
        rig.device.deliverKey?.invoke(key)
        rig.worker.runAll()
        assertEquals(UnlockMode.UNLOCKED, rig.controller.mode)
        assertTrue(key.isWiped())
    }

    @Test
    fun aListReadThatLandsAfterALockIsDroppedAndTheKeyWiped() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        val key = ByteArray(32) { 1 }
        rig.device.deliverKey?.invoke(key)
        // The screen is left before the background read runs.
        rig.controller.lock()
        rig.worker.runAll()
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
        assertTrue(rig.controller.items.isEmpty())
        assertTrue(key.isWiped())
    }

    @Test
    fun aKeyThatArrivesAfterALockIsNotReadAtAll() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        rig.controller.lock()
        val key = ByteArray(32) { 1 }
        rig.device.deliverKey?.invoke(key)
        rig.worker.runAll()
        assertTrue(rig.readKeys.isEmpty())
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
        assertTrue(key.isWiped())
    }

    @Test
    fun aRefusedListReadShowsTheListFailedNotice() {
        val rig = Rig(answer = null)
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        rig.device.deliverKey?.invoke(ByteArray(32) { 1 })
        rig.worker.runAll()
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
        assertEquals(UnlockNotice.LIST_FAILED, rig.controller.notice)
    }

    @Test
    fun invalidatedUnlockAsksForReEnrolment() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        rig.device.deliverUnlockFailure?.invoke(UnlockFailure.INVALIDATED)
        assertEquals(UnlockMode.REENROL, rig.controller.mode)
        assertEquals(UnlockNotice.REENROL_INVALIDATED, rig.controller.notice)
    }

    @Test
    fun cancelledUnlockShowsNoNotice() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        rig.device.deliverUnlockFailure?.invoke(UnlockFailure.CANCELLED)
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
        assertNull(rig.controller.notice)
    }

    @Test
    fun unavailableUnlockShowsTheUnavailableNotice() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        rig.device.deliverUnlockFailure?.invoke(UnlockFailure.UNAVAILABLE)
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
        assertEquals(UnlockNotice.UNLOCK_UNAVAILABLE, rig.controller.notice)
    }

    @Test
    fun missingPasswordIsRefusedWithoutAskingTheVault() {
        val rig = Rig(enrolled = false, root = ByteArray(32) { 5 })
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "", secret = "secret")
        assertEquals(0, rig.enrolAttempts)
        assertNull(rig.device.sealedRoot)
        assertEquals(UnlockNotice.ENROL_MISSING, rig.controller.notice)
    }

    @Test
    fun aMissingSecretKeyIsRefusedWithoutAskingTheVault() {
        val rig = Rig(enrolled = false, root = ByteArray(32) { 5 })
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "password", secret = "")
        assertEquals(0, rig.enrolAttempts)
        assertEquals(UnlockNotice.ENROL_MISSING, rig.controller.notice)
    }

    @Test
    fun aRefusedRootKeyIsNotSealed() {
        val rig = Rig(enrolled = false, root = null)
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "password", secret = "secret")
        rig.worker.runAll()
        assertEquals(1, rig.enrolAttempts)
        assertNull(rig.device.sealedRoot)
        assertEquals(UnlockNotice.ENROL_REFUSED, rig.controller.notice)
    }

    @Test
    fun theRootKeyIsWipedWhenEnrolmentCompletes() {
        val root = ByteArray(32) { 5 }
        val rig = Rig(enrolled = false, root = root)
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "password", secret = "secret")
        rig.worker.runAll()
        assertSame(root, rig.device.sealedRoot)
        rig.device.deliverDone?.invoke()
        assertTrue(root.isWiped())
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
        assertEquals(UnlockNotice.ENROL_DONE, rig.controller.notice)
    }

    @Test
    fun aRootKeyThatArrivesAfterALockIsWipedAndNotSealed() {
        val root = ByteArray(32) { 5 }
        val rig = Rig(enrolled = false, root = root)
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "password", secret = "secret")
        rig.controller.lock()
        rig.worker.runAll()
        assertNull(rig.device.sealedRoot)
        assertTrue(root.isWiped())
    }

    @Test
    fun aCancelledEnrolmentWipesTheRootKeyAndShowsTheCancelNotice() {
        val root = ByteArray(32) { 5 }
        val rig = Rig(enrolled = false, root = root)
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "password", secret = "secret")
        rig.worker.runAll()
        rig.device.deliverEnrolFailure?.invoke(UnlockFailure.CANCELLED)
        assertTrue(root.isWiped())
        assertEquals(UnlockMode.ENROL, rig.controller.mode)
        assertEquals(UnlockNotice.ENROL_CANCELLED, rig.controller.notice)
    }

    @Test
    fun aKeyTheShutDownWorkerRefusesIsWipedAndNotRead() {
        val rig = Rig()
        rig.controller.start(libraryMatches = true)
        rig.controller.startUnlock()
        rig.worker.shutDown = true
        val key = ByteArray(32) { 1 }
        rig.device.deliverKey?.invoke(key)
        assertTrue(key.isWiped())
        assertTrue(rig.readKeys.isEmpty())
        assertEquals(UnlockMode.LOCKED, rig.controller.mode)
    }

    @Test
    fun aRootKeyThatArrivesAfterTheHostIsGoneIsWipedAndNotSealed() {
        val root = ByteArray(32) { 5 }
        val rig = Rig(enrolled = false, root = root)
        rig.controller.start(libraryMatches = true)
        rig.controller.submitEnrol(password = "password", secret = "secret")
        rig.host.gone = true
        rig.worker.runAll()
        assertNull(rig.device.sealedRoot)
        assertTrue(root.isWiped())
    }
}
