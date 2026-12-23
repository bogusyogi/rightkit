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

    private fun controller(modelDir: File = File("."), worker: Executor = direct) = DictationController(
        DictationEngineHolder(modelDir, { "missing" }) { engine },
        capture,
        worker,
        direct,
    ) {}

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
    fun closingBeforeTheModelIsReadyNeverOpensTheMicrophone() {
        val c = controller(worker = { queued.add(it) })
        c.start()
        c.close()
        queued.removeFirst().run()
        assertFalse(capture.running)
        assertFalse(c.state.recording)
    }
}
