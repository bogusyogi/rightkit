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
)

/**
 * Record, then transcribe the whole utterance. Call every method on the thread [main] posts to;
 * engine work runs on [worker] and [onState] is called on [main].
 */
class DictationController(
    private val holder: DictationEngineHolder,
    private val capture: AudioCapture,
    private val worker: Executor,
    private val main: Executor,
    private val onState: (DictationState) -> Unit,
) {
    var state = DictationState()
        private set
    private var closed = false

    /** Ignored while recording or transcribing. The host checks the microphone permission first. */
    fun start() {
        if (closed || state.recording || state.busy) return
        update(state.copy(status = DictationStatus.LoadingModel))
        worker.execute {
            val ready = runCatching { holder.ensureModel().sessionStart() }
            main.execute {
                if (closed) return@execute
                ready.onFailure {
                    update(state.copy(status = DictationStatus.NotReady(it.message)))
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

    private fun update(next: DictationState) {
        state = next
        onState(next)
    }
}
