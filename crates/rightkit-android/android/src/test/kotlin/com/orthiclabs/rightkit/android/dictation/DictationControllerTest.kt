package com.orthiclabs.rightkit.android.dictation

import java.io.File
import java.util.concurrent.Executor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private class ScriptedEngine(var transcript: String = "hello", var failFinish: Boolean = false) : DictationEngine {
    val calls = mutableListOf<String>()
    private var loaded = false
    override fun isModelLoaded() = loaded
    override fun loadModel(path: String) {
        loaded = true
        calls += "load"
    }
    override fun sessionStart() {
        calls += "start"
    }
    override fun pushPcm(samples: List<Short>) {
        calls += "push"
    }
    override fun sessionFinish(): String {
        calls += "finish"
        if (failFinish) error("decode")
        return transcript
    }
}

private class ScriptedCapture(var opens: Boolean = true) : AudioCapture {
    var running = false
    override fun start(): Boolean {
        running = opens
        return opens
    }
    override fun stop() {
        running = false
    }
}

class DictationControllerTest {
    private val engine = ScriptedEngine()
    private val capture = ScriptedCapture()
    private val queued = ArrayDeque<Runnable>()
    private val direct = Executor { it.run() }
    private var granted = true
    private var onFrame: (ShortArray) -> Unit = {}
    private var onStopped: (Exception) -> Unit = {}

    private fun controller(modelDir: File = File("."), worker: Executor = direct) = DictationController(
        DictationEngineHolder(modelDir, { "missing" }) { engine },
        { frame, stopped ->
            onFrame = frame
            onStopped = stopped
            capture
        },
        worker,
        direct,
        { granted },
    ) {}

    @Test
    fun aSecondTapWhileTheModelLoadsDoesNotRestartTheSession() {
        val c = controller(worker = { queued.add(it) })
        c.toggle()
        c.toggle()
        assertEquals(1, queued.size)
        queued.removeFirst().run()
        assertTrue(c.state.recording)
        assertEquals(listOf("load", "start"), engine.calls)
    }

    @Test
    fun aRecordRequestStartsOnceAndIsDroppedWithoutThePermission() {
        granted = false
        val c = controller()
        c.requestRecord()
        c.takeRecordRequest()
        assertFalse(c.state.recordRequested)
        assertFalse(c.state.canToggle)
        assertTrue(engine.calls.isEmpty())
        c.onPermissionResult(true)
        c.takeRecordRequest()
        assertTrue(engine.calls.isEmpty())
        c.requestRecord()
        c.takeRecordRequest()
        c.takeRecordRequest()
        assertTrue(c.state.recording)
        assertEquals(listOf("load", "start"), engine.calls)
    }

    @Test
    fun resumeRereadsThePermissionAndStopTranscribesOnlyARecording() {
        granted = false
        val c = controller()
        assertFalse(c.state.microphoneGranted)
        assertTrue(c.state.modelPresent)
        granted = true
        c.onResume()
        assertTrue(c.state.microphoneGranted)
        c.onStop()
        assertTrue(engine.calls.isEmpty())
        c.start()
        c.onStop()
        assertEquals("hello", c.state.transcript)
    }

    @Test
    fun aCaptureThatEndsItselfIsReportedAndWhatWasRecordedIsTranscribed() {
        val c = controller()
        c.start()
        onFrame(shortArrayOf(1))
        onStopped(IllegalStateException("session too long"))
        assertEquals("session too long", c.state.stoppedBy?.message)
        assertFalse(c.state.recording)
        assertEquals("hello", c.state.transcript)
        assertEquals(listOf("load", "start", "push", "finish"), engine.calls)
        c.start()
        assertEquals(null, c.state.stoppedBy)
    }

    @Test
    fun oneHolderPerProcessFindsTheModelUnderTheFilesDirectory() {
        var created = 0
        val shared = ProcessDictationEngine("models/m", { "missing" }) { _, _ ->
            created++
            engine
        }
        val holder = shared.holder(File("files"), "libs")
        assertTrue(holder === shared.holder(File("other"), "libs"))
        assertEquals(File(File("files"), "models/m"), holder.modelDir)
        assertEquals(0, created)
        holder.get()
        holder.get()
        assertEquals(1, created)
    }

    @Test
    fun recordsThenTranscribesAndLoadsTheModelOnce() {
        val c = controller()
        c.start()
        assertTrue(c.state.recording)
        assertEquals(DictationStatus.Recording, c.state.status)
        c.stop()
        assertEquals("hello", c.state.transcript)
        assertEquals(DictationStatus.Idle, c.state.status)
        assertFalse(c.state.busy)
        assertFalse(capture.running)
        assertEquals(listOf("load", "start", "finish"), engine.calls)
    }

    @Test
    fun aMissingModelIsNotReadyAndTheMicrophoneStaysClosed() {
        val c = controller(File("no-such-model-dir"))
        c.start()
        assertEquals(DictationStatus.NotReady("missing"), c.state.status)
        assertFalse(capture.running)
    }

    @Test
    fun reportsAClosedMicrophoneSilenceAndADecodeFailure() {
        val c = controller()
        capture.opens = false
        c.start()
        assertEquals(DictationStatus.MicrophoneFailed, c.state.status)
        capture.opens = true
        engine.transcript = ""
        c.start()
        c.stop()
        assertEquals(DictationStatus.NoSpeech, c.state.status)
        engine.failFinish = true
        c.start()
        c.stop()
        assertEquals(DictationStatus.TranscriptionFailed("decode"), c.state.status)
    }

    @Test
    fun leavingWhileTheModelLoadsKeepsTheMicrophoneClosedAndTheNextTapRecords() {
        val c = controller(worker = { queued.add(it) })
        c.start()
        c.onStop()
        c.onResume()
        queued.removeFirst().run()
        assertFalse(capture.running)
        assertFalse(c.state.recording)
        assertEquals(DictationStatus.Idle, c.state.status)
        c.start()
        queued.removeFirst().run()
        assertTrue(c.state.recording)
    }

    @Test
    fun aTapAfterComingBackWhileTheModelStillLoadsRecordsOnce() {
        val c = controller(worker = { queued.add(it) })
        c.start()
        c.onStop()
        c.start()
        assertEquals(1, queued.size)
        queued.removeFirst().run()
        assertTrue(c.state.recording)
        assertEquals(listOf("load", "start"), engine.calls)
    }

    @Test
    fun closingBeforeTheModelIsReadyNeverOpensTheMicrophone() {
        val c = controller(worker = { queued.add(it) })
        c.start()
        c.close()
        queued.removeFirst().run()
        assertFalse(capture.running)
        assertFalse(c.state.recording)
    }
}
