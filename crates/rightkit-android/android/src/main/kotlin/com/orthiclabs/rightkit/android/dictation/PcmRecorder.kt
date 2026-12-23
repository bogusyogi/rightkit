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

/**
 * 16 kHz mono PCM16 capture in 20 ms frames, delivered on a capture thread. [stop] joins that
 * thread, so no frame arrives after it returns (bounded wait). The host holds RECORD_AUDIO.
 */
class PcmRecorder(
    private val threadName: String = "rightkit-pcm",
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
            val buf = ShortArray(frame)
            while (running) {
                val n = rec.read(buf, 0, buf.size)
                if (n > 0) onFrame(buf.copyOf(n)) else if (n < 0) break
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
