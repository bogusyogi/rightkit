package com.orthiclabs.rightkit.android.agent

import android.os.Handler
import android.os.Looper

internal object Background {
    private val main = Handler(Looper.getMainLooper())

    fun <T> run(work: () -> T, done: (Result<T>) -> Unit) {
        Thread {
            val result = runCatching(work)
            main.post { done(result) }
        }.apply { isDaemon = true; name = "rightkit-agent-io" }.start()
    }

    fun worker(name: String, body: () -> Unit): Thread =
        Thread(body).apply { isDaemon = true; this.name = name; start() }

    fun onMain(block: () -> Unit) {
        main.post(block)
    }
}
