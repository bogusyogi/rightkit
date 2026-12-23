package com.orthiclabs.rightkit.android.agent

/**
 * Screen state the host renders. There is one observer; it gets the current state when it is set and
 * every change after that. Use from the main thread only.
 */
abstract class StateHolder<S>(initial: S) {
    var state: S = initial
        private set
    private var observer: ((S) -> Unit)? = null

    fun observe(observer: ((S) -> Unit)?) {
        this.observer = observer
        observer?.invoke(state)
    }

    protected fun update(change: (S) -> S) {
        state = change(state)
        observer?.invoke(state)
    }
}
