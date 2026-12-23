package com.orthiclabs.rightkit.android.dictation

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder

/** A microphone a [DictationController] can start and stop. */
interface AudioCapture {
    /** False when the microphone could not be opened. */
    fun start(): Boolean

    fun stop()
}

/** Builds the capture of a [DictationController] around its frame and failure receivers. */
typealias CaptureFactory = (onFrame: (ShortArray) -> Unit, onStopped: (Exception) -> Unit) -> AudioCapture

/** A [PcmRecorder] whose capture thread is named [threadName]. */
fun pcmCapture(threadName: String = "rightkit-pcm"): CaptureFactory =
    { onFrame, onStopped -> PcmRecorder(threadName, onStopped, onFrame) }

/**
 * 16 kHz mono PCM16 capture in 20 ms frames, delivered on a capture thread. [stop] joins that
 * thread, so no frame arrives after it returns (bounded wait). The host holds RECORD_AUDIO.
 *
 * When [onFrame] throws (for example the engine's session is full), capture ends, frames already
 * accepted stay with the receiver, and [onStopped] is called once on the capture thread. The host
 * posts to its own thread and then stops as usual to transcribe what was kept.
 */
class PcmRecorder(
    private val threadName: String = "rightkit-pcm",
    private val onStopped: (Exception) -> Unit = {},
    private val onFrame: (ShortArray) -> Unit,
) : AudioCapture {
    companion object {
        const val SAMPLE_RATE = 16_000
    }

    @Volatile private var running = false
    private var record: AudioRecord? = null
    private var thread: Thread? = null

    @SuppressLint("MissingPermission")
    @Synchronized
    override fun start(): Boolean {
        if (running) return true
        stop() // releases a recorder left by a capture that ended itself
        val minBuf = AudioRecord.getMinBufferSize(
            SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBuf <= 0) return false
        val frame = SAMPLE_RATE / 50
        val rec = AudioRecord(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
            maxOf(minBuf, frame * 4 * 2),
        )
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            rec.release()
            return false
        }
        rec.startRecording()
        record = rec
        running = true
        thread = Thread({
            val failure = pumpFrames(frame, { running }, { rec.read(it, 0, it.size) }, onFrame)
            if (failure != null) {
                // Not stop(): it joins this thread. The next stop() or start() releases [rec].
                running = false
                runCatching { rec.stop() }
                onStopped(failure)
            }
        }, threadName).also { it.start() }
        return true
    }

    @Synchronized
    override fun stop() {
        running = false
        thread?.join(500)
        thread = null
        record?.let {
            runCatching { it.stop() }
            it.release()
        }
        record = null
    }
}

/**
 * Delivers frames until [running] is false or [read] reports an error. Returns what [onFrame]
 * threw, after which nothing more is read.
 */
internal fun pumpFrames(
    frameSize: Int,
    running: () -> Boolean,
    read: (ShortArray) -> Int,
    onFrame: (ShortArray) -> Unit,
): Exception? {
    val buf = ShortArray(frameSize)
    while (running()) {
        val n = read(buf)
        if (n < 0) break
        if (n == 0) continue
        try {
            onFrame(buf.copyOf(n))
        } catch (e: Exception) {
            return e
        }
    }
    return null
}
