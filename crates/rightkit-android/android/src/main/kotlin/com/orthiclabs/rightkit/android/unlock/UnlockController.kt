package com.orthiclabs.rightkit.android.unlock

import com.orthiclabs.rightkit.android.items.ItemIndex
import com.orthiclabs.rightkit.android.items.ListItem
import org.json.JSONObject
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/** The screen the controller is on. [BROKEN]: the native library does not match this build. */
public enum class UnlockMode { BROKEN, ENROL, REENROL, LOCKED, UNLOCKED }

/** A notice for the person, as a key. The app maps each key to its own wording. */
public enum class UnlockNotice {
    LIST_FAILED,
    REENROL_INVALIDATED,
    UNLOCK_UNAVAILABLE,
    UNLOCK_FAILED,
    ENROL_MISSING,
    ENROL_REFUSED,
    ENROL_DONE,
    ENROL_CANCELLED,
    ENROL_UNAVAILABLE,
    ENROL_FAILED,
}

/** The prompt titles and the cancel label, in the app's words. */
public class UnlockPrompts(
    public val unlockTitle: String,
    public val enrolTitle: String,
    public val negative: String,
)

/** What the controller needs from its activity. [A] is the activity type; [gone] is true once it is finishing or destroyed. */
public interface UnlockHost<A : Any> {
    public val activity: A
    public val gone: Boolean

    /** Runs [block] on the main thread. */
    public fun runOnMain(block: () -> Unit)

    /** The state changed: the screen should be drawn again. */
    public fun stateChanged()
}

/**
 * The lock, unlock and enrolment state machine of the launcher screen. It owns no view and no string. It holds the list only
 * while unlocked and never keeps the root key or the typed password beyond the call that uses them.
 *
 * Every lock bumps an epoch. A result that began before the latest lock is dropped, wiped if it is a key, so nothing shows or
 * unlocks after the screen was left. The unlock prompt captures the epoch when it starts, so a key that arrives after a lock
 * is never read.
 *
 * [readAnswer] reads the list with the root key and returns the answer, or null when the vault refused. It is called on
 * [worker] and must not keep the key. [enrolRootKey] asks the vault for the root key from the typed password and Secret Key,
 * or returns null when refused. It is called on [worker].
 */
public class UnlockController<A : Any>(
    private val device: UnlockDevice<A>,
    private val host: UnlockHost<A>,
    private val prompts: UnlockPrompts,
    private val readAnswer: (ByteArray) -> JSONObject?,
    private val enrolRootKey: (password: String, secret: String) -> ByteArray?,
    private val worker: Executor,
) {
    public var mode: UnlockMode = UnlockMode.LOCKED
        private set

    public var notice: UnlockNotice? = null
        private set

    public var items: List<ListItem> = emptyList()
        private set

    // Bumped by every lock. A background result from before a lock is dropped.
    private var epoch = 0

    /** Sets the first screen: broken when the library does not match, otherwise enrolment or locked. */
    public fun start(libraryMatches: Boolean) {
        mode = when {
            !libraryMatches -> UnlockMode.BROKEN
            device.isEnrolled() -> UnlockMode.LOCKED
            else -> UnlockMode.ENROL
        }
        host.stateChanged()
    }

    /** Whether a strong biometric can be used right now. */
    public fun canUnlock(): Boolean = device.canAuthenticate()

    /** Drops the list and any pending result, and shows the locked screen (or enrolment, when device unlock is off). */
    public fun lock() {
        if (mode == UnlockMode.BROKEN) return
        epoch++
        items = emptyList()
        notice = null
        mode = if (device.isEnrolled()) UnlockMode.LOCKED else UnlockMode.ENROL
        host.stateChanged()
    }

    /** Prompts for the person; a key that arrives after a lock is wiped and not read. */
    public fun startUnlock() {
        val started = epoch
        device.unlock(
            activity = host.activity,
            title = prompts.unlockTitle,
            subtitle = null,
            negative = prompts.negative,
            onKey = { key -> readItems(key, started) },
            onFailure = { failure -> onUnlockFailure(failure) },
        )
    }

    /** Takes the typed password and Secret Key, asks the vault for the root key, then seals it under the biometric key. */
    public fun submitEnrol(password: String, secret: String) {
        if (password.isEmpty() || secret.isEmpty()) {
            notice = UnlockNotice.ENROL_MISSING
            host.stateChanged()
            return
        }
        val started = epoch
        background {
            val rootKey = enrolRootKey(password, secret)
            foreground(onSkipped = { rootKey?.fill(0) }) {
                if (started != epoch) {
                    rootKey?.fill(0)
                } else if (rootKey == null) {
                    notice = UnlockNotice.ENROL_REFUSED
                    host.stateChanged()
                } else {
                    seal(rootKey)
                }
            }
        }
    }

    /** Reads the list with the root key, then wipes the key whatever the answer. */
    private fun readItems(key: ByteArray, started: Int) {
        if (started != epoch) {
            key.fill(0)
            return
        }
        background(onRejected = { key.fill(0) }) {
            val answer = try {
                readAnswer(key)
            } finally {
                key.fill(0)
            }
            val rows = answer?.let { ItemIndex.parse(it) }
            foreground {
                if (started == epoch) {
                    if (rows == null) {
                        mode = UnlockMode.LOCKED
                        notice = UnlockNotice.LIST_FAILED
                    } else {
                        items = rows
                        mode = UnlockMode.UNLOCKED
                        notice = null
                    }
                    host.stateChanged()
                }
            }
        }
    }

    private fun onUnlockFailure(failure: UnlockFailure) {
        when (failure) {
            UnlockFailure.INVALIDATED -> {
                mode = UnlockMode.REENROL
                notice = UnlockNotice.REENROL_INVALIDATED
            }
            UnlockFailure.NOT_ENROLLED -> {
                mode = UnlockMode.ENROL
                notice = null
            }
            UnlockFailure.CANCELLED -> {
                mode = UnlockMode.LOCKED
                notice = null
            }
            UnlockFailure.UNAVAILABLE -> {
                mode = UnlockMode.LOCKED
                notice = UnlockNotice.UNLOCK_UNAVAILABLE
            }
            UnlockFailure.FAILED -> {
                mode = UnlockMode.LOCKED
                notice = UnlockNotice.UNLOCK_FAILED
            }
        }
        host.stateChanged()
    }

    /** Seals [rootKey] under a new biometric key (replacing any earlier one) and wipes it in both outcomes. */
    private fun seal(rootKey: ByteArray) {
        device.enroll(
            activity = host.activity,
            rootKey = rootKey,
            title = prompts.enrolTitle,
            negative = prompts.negative,
            onDone = {
                rootKey.fill(0)
                mode = UnlockMode.LOCKED
                notice = UnlockNotice.ENROL_DONE
                host.stateChanged()
            },
            onFailure = { failure ->
                rootKey.fill(0)
                notice = when (failure) {
                    UnlockFailure.CANCELLED -> UnlockNotice.ENROL_CANCELLED
                    UnlockFailure.UNAVAILABLE -> UnlockNotice.ENROL_UNAVAILABLE
                    else -> UnlockNotice.ENROL_FAILED
                }
                mode = if (device.isEnrolled()) UnlockMode.LOCKED else UnlockMode.ENROL
                host.stateChanged()
            },
        )
    }

    /** Runs [block] on the worker. When the worker has shut down, [onRejected] runs instead so a secret is still wiped. */
    private fun background(onRejected: () -> Unit = {}, block: () -> Unit) {
        try {
            worker.execute(block)
        } catch (e: RejectedExecutionException) {
            // The activity is finishing; nothing is waiting for the result.
            onRejected()
        }
    }

    /** Runs [block] on the main thread, or [onSkipped] when the activity is finishing, so a secret is still wiped. */
    private fun foreground(onSkipped: () -> Unit = {}, block: () -> Unit) {
        host.runOnMain {
            if (host.gone) onSkipped() else block()
        }
    }
}
