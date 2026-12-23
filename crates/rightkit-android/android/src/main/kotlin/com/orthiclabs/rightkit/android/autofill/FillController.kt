package com.orthiclabs.rightkit.android.autofill

import com.orthiclabs.rightkit.android.provider.NativeCall
import com.orthiclabs.rightkit.android.unlock.OperationThreads
import com.orthiclabs.rightkit.android.unlock.UnlockDevice
import com.orthiclabs.rightkit.android.unlock.UnlockFailure
import org.json.JSONArray

/** One login a chooser offers. No password. */
public class LoginChoice(
    public val id: String,
    public val title: String,
    public val username: String,
)

/** What [FillController] needs from the app's screen. Every method is called on the main thread. */
public interface FillScreen {
    /** Offers several logins. The screen calls [onPick], with an index into [logins], or [onCancel]. */
    public fun choose(logins: List<LoginChoice>, onPick: (index: Int) -> Unit, onCancel: () -> Unit)

    /** Returns the values to the framework. */
    public fun fill(username: String, password: String)

    /** No login matches this target. [cancel] follows. */
    public fun noLogin()

    /** The flow ended with nothing filled. */
    public fun cancel()
}

/**
 * The flow behind an authenticated dataset: verify the person, list the logins bound to the target, then none, one or a
 * choice, and reveal. It owns the root key's lifetime: the key is wiped when the reveal returns and on every other exit.
 * [list] and [reveal] run on the worker, decide the target in Rust and must not keep the key. Call [close] when the activity
 * is destroyed, so a key waiting on a choice is wiped.
 */
public class FillController<A : Any>(
    private val device: UnlockDevice<A>,
    private val activity: A,
    private val threads: OperationThreads,
    private val list: (rootKey: ByteArray) -> NativeCall,
    private val reveal: (rootKey: ByteArray, itemId: String) -> NativeCall,
    private val screen: FillScreen,
) {
    /** The key waiting for the person's choice. Main thread only. */
    private var held: ByteArray? = null
    private var closed = false

    public fun start(title: String, negative: String, onFailure: (UnlockFailure) -> Unit) {
        device.unlock(
            activity = activity,
            title = title,
            subtitle = null,
            negative = negative,
            onKey = { key -> listLogins(key) },
            onFailure = onFailure,
        )
    }

    public fun close() {
        closed = true
        held?.fill(0)
        held = null
    }

    private fun listLogins(key: ByteArray) {
        threads.background(onRejected = { key.fill(0) }) {
            val logins = try {
                val listed = list(key)
                if (listed.ok) listed.json.optJSONArray("logins") else null
            } catch (e: Throwable) {
                key.fill(0)
                throw e
            }
            threads.foreground(onSkipped = { key.fill(0) }) {
                when {
                    closed -> key.fill(0)
                    logins == null -> end(key)
                    logins.length() == 0 -> {
                        key.fill(0)
                        screen.noLogin()
                        screen.cancel()
                    }
                    logins.length() == 1 -> revealOne(key, logins.optJSONObject(0)?.optString("id", "").orEmpty())
                    else -> offer(key, logins)
                }
            }
        }
    }

    private fun offer(key: ByteArray, logins: JSONArray) {
        val choices = mutableListOf<LoginChoice>()
        for (i in 0 until logins.length()) {
            val login = logins.optJSONObject(i) ?: continue
            val id = login.optString("id", "")
            if (id.isEmpty()) continue
            choices += LoginChoice(id, login.optString("title", ""), login.optString("username", ""))
        }
        held = key
        screen.choose(
            choices,
            { index -> takeKey()?.let { revealOne(it, choices.getOrNull(index)?.id.orEmpty()) } },
            { takeKey()?.let { end(it) } },
        )
    }

    /** The waiting key, once: a second pick or a cancel after a pick does nothing. */
    private fun takeKey(): ByteArray? = held.also { held = null }

    private fun revealOne(key: ByteArray, itemId: String) {
        if (itemId.isEmpty()) {
            end(key)
            return
        }
        threads.background(onRejected = { key.fill(0) }) {
            val answer = try {
                reveal(key, itemId)
            } finally {
                key.fill(0)
            }
            threads.foreground {
                val username = answer.okText("username")
                val password = answer.okText("password")
                if (username == null || password == null) screen.cancel() else screen.fill(username, password)
            }
        }
    }

    private fun end(key: ByteArray) {
        key.fill(0)
        screen.cancel()
    }
}
