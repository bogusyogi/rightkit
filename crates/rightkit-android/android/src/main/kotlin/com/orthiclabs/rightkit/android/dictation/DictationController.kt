package com.orthiclabs.rightkit.android.dictation

import java.util.concurrent.Executor

/** What the dictation is doing. The host maps each case to its own wording. */
sealed class DictationStatus {
    object Idle : DictationStatus()
    object LoadingModel : DictationStatus()
    object Recording : DictationStatus()
    object Transcribing : DictationStatus()
    object NoSpeech : DictationStatus()
    object MicrophoneFailed : DictationStatus()
    data class NotReady(val reason: String?) : DictationStatus()
    data class TranscriptionFailed(val reason: String?) : DictationStatus()
}

data class DictationState(
    val recording: Boolean = false,
    val busy: Boolean = false,
    val transcript: String = "",
    val status: DictationStatus = DictationStatus.Idle,
    val microphoneGranted: Boolean = false,
    val modelPresent: Boolean = false,
    /** A launch asked to record and [DictationController.takeRecordRequest] has not run yet. */
    val recordRequested: Boolean = false,
    /** Why capture ended by itself; what was recorded before is still transcribed. */
    val stoppedBy: Exception? = null,
) {
    /** Whether the record control accepts a tap. */
    val canToggle: Boolean get() = microphoneGranted && !busy
}

/**
 * Record, then transcribe the whole utterance. Call every method on the thread [main] posts to;
 * engine work runs on [worker] and [onState] is called on [main]. Read [state] once after
 * construction; [onState] reports changes only. The host forwards its lifecycle to [onResume],
 * [onStop] and [close], and its permission prompt's answer to [onPermissionResult].
 */
class DictationController(
    private val holder: DictationEngineHolder,
    captureFactory: CaptureFactory,
    private val worker: Executor,
    private val main: Executor,
    private val microphoneGranted: () -> Boolean,
    private val onState: (DictationState) -> Unit,
) {
    var state = DictationState(
        microphoneGranted = microphoneGranted(),
        modelPresent = holder.modelDir.isDirectory,
    )
        private set
    private var closed = false
    private var startWanted = false
    private val capture = captureFactory(
        { holder.get().pushPcm(it.toList()) },
        { failure -> main.execute { captureFailed(failure) } },
    )

    fun requestRecord() {
        update(state.copy(recordRequested = true))
    }

    /** Starts the requested recording once. Without the permission the request is dropped. */
    fun takeRecordRequest() {
        if (!state.recordRequested) return
        update(state.copy(recordRequested = false))
        start()
    }

    fun toggle() {
        if (state.recording) stop() else start()
    }

    fun onPermissionResult(granted: Boolean) {
        update(state.copy(microphoneGranted = granted))
    }

    fun onResume() {
        update(state.copy(microphoneGranted = microphoneGranted(), modelPresent = holder.modelDir.isDirectory))
    }

    /** Ends a recording. One still waiting for the model does not open the microphone afterwards. */
    fun onStop() {
        startWanted = false
        if (state.recording) stop()
    }

    /**
     * Ignored without the permission and while recording or transcribing. While the model loads it
     * starts nothing new; it only asks again for the recording [onStop] cancelled.
     */
    fun start() {
        if (closed || !state.microphoneGranted) return
        if (state.stoppedBy != null) update(state.copy(stoppedBy = null))
        if (state.recording || state.busy) return
        startWanted = true
        if (state.status == DictationStatus.LoadingModel) return
        update(state.copy(status = DictationStatus.LoadingModel))
        worker.execute {
            val ready = runCatching { holder.ensureModel().sessionStart() }
            main.execute {
                if (closed) return@execute
                ready.onFailure {
                    update(state.copy(status = DictationStatus.NotReady(it.message)))
                    return@execute
                }
                if (!startWanted) {
                    update(state.copy(status = DictationStatus.Idle))
                    return@execute
                }
                update(
                    if (capture.start()) state.copy(recording = true, status = DictationStatus.Recording)
                    else state.copy(status = DictationStatus.MicrophoneFailed),
                )
            }
        }
    }

    fun stop() {
        if (closed) return
        capture.stop()
        update(state.copy(recording = false, busy = true, status = DictationStatus.Transcribing))
        worker.execute {
            val result = runCatching { holder.ensureModel().sessionFinish() }
            main.execute {
                if (closed) return@execute
                result.onSuccess {
                    val status = if (it.isEmpty()) DictationStatus.NoSpeech else DictationStatus.Idle
                    update(state.copy(busy = false, transcript = it, status = status))
                }.onFailure {
                    update(state.copy(busy = false, status = DictationStatus.TranscriptionFailed(it.message)))
                }
            }
        }
    }

    /** Releases the microphone; later results are dropped. */
    fun close() {
        closed = true
        capture.stop()
    }

    private fun captureFailed(failure: Exception) {
        if (closed || !state.recording) return
        update(state.copy(stoppedBy = failure))
        stop()
    }

    private fun update(next: DictationState) {
        state = next
        onState(next)
    }
}
