package com.orthiclabs.rightkit.android.unlock

import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/** Where a verified operation runs: [worker] for the native call, [onMain] for the screen; [gone] once it is finishing. */
public class OperationThreads(
    private val worker: Executor,
    private val onMain: (() -> Unit) -> Unit,
    private val gone: () -> Boolean,
) {
    /** Runs [block] on the worker. When the worker has shut down, [onRejected] runs instead so a secret is still wiped. */
    public fun background(onRejected: () -> Unit = {}, block: () -> Unit) {
        try {
            worker.execute(block)
        } catch (e: RejectedExecutionException) {
            // The activity is finishing; nothing is waiting for the result.
            onRejected()
        }
    }

    /** Runs [block] on the main thread, or [onSkipped] when the activity is finishing, so a secret is still wiped. */
    public fun foreground(onSkipped: () -> Unit = {}, block: () -> Unit) {
        onMain {
            if (gone()) onSkipped() else block()
        }
    }
}

/**
 * One operation that needs the person verified: prompt, one call with the released root key, wipe the key, hand the answer
 * back on the main thread. The key never outlives [call], which runs on the worker and must not keep it.
 */
public class VerifiedRunner<A : Any>(
    private val device: UnlockDevice<A>,
    private val activity: A,
    private val threads: OperationThreads,
) {
    public fun <R> run(
        title: String,
        subtitle: String?,
        negative: String,
        call: (rootKey: ByteArray) -> R,
        onResult: (R) -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        device.unlock(
            activity = activity,
            title = title,
            subtitle = subtitle,
            negative = negative,
            onKey = { key ->
                threads.background(onRejected = { key.fill(0) }) {
                    val answer = try {
                        call(key)
                    } finally {
                        key.fill(0)
                    }
                    threads.foreground { onResult(answer) }
                }
            },
            onFailure = onFailure,
        )
    }
}
