package com.orthiclabs.rightkit.android.launcher

import com.orthiclabs.rightkit.android.unlock.UnlockDevice
import com.orthiclabs.rightkit.android.unlock.UnlockFailure
import org.json.JSONObject
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/** The prompt titles and the cancel label, in the app's words. */
public class UnlockPrompts(
    public val unlockTitle: String,
    public val enrolTitle: String,
    public val negative: String,
)

/** What the driver needs from its activity. [A] is the activity type; [gone] is true once it is finishing or destroyed. */
public interface LauncherHost<A : Any> {
    public val activity: A
    public val gone: Boolean

    /** Runs [block] on the main thread. */
    public fun runOnMain(block: () -> Unit)

    /** The view changed: the screen should be drawn again. */
    public fun stateChanged()
}

/** The native screen state. Each answer is the native envelope, or null when the native side failed. */
public interface LauncherCore {
    public fun event(eventJson: String): JSONObject?

    public fun submit(formJson: String, accountPassword: String, password: String, confirmation: String): JSONObject?

    public fun open(rootKey: ByteArray, contextJson: String): JSONObject?

    public fun enrol(password: String, contextJson: String): ByteArray?
}

/** What the create screen was given. */
public class CreateForm(
    public val email: String,
    public val accountPassword: String,
    public val existingAccount: Boolean,
    public val totpCode: String,
    public val password: String,
    public val confirmation: String,
)

/**
 * The launcher's hands: it shows the device's prompts, runs the slow calls on [worker], reports what happened to [core] and
 * wipes every root key it is given. It decides nothing; [view] is the core's last answer.
 */
public class LauncherDriver<A : Any>(
    private val device: UnlockDevice<A>,
    private val host: LauncherHost<A>,
    private val prompts: UnlockPrompts,
    private val core: LauncherCore,
    private val worker: Executor,
) {
    public var view: LauncherView = LauncherView(LauncherMode.BROKEN)
        private set

    private var broken = false

    public fun start(libraryMatches: Boolean) {
        broken = !libraryMatches
        report("start")
    }

    /** Whether the person can be verified right now. */
    public fun canUnlock(): Boolean = device.canAuthenticate()

    public fun lock() {
        report("lock")
    }

    /** The activity was stopped. */
    public fun screenLeft() {
        report("screen_left") { put("covers", device.promptCoversScreen) }
    }

    public fun recoveryCodeKept() {
        report("recovery_code_kept")
    }

    /** Filters the list. The screen is not redrawn, so the search field keeps its place; read [view]. */
    public fun search(query: String) {
        ask("search") { put("query", query) }?.let { view = it }
    }

    public fun startUnlock() {
        val context = context(view.epoch)
        ask("prompt_started")
        device.unlock(
            activity = host.activity,
            title = prompts.unlockTitle,
            subtitle = null,
            negative = prompts.negative,
            onKey = { key ->
                background(onRejected = { key.fill(0) }) {
                    val answer = try {
                        core.open(key, context)
                    } finally {
                        key.fill(0)
                    }
                    foreground { show(answer?.let { LauncherView.parse(it) }) }
                }
            },
            onFailure = { failure -> report("unlock_failed") { put("failure", name(failure)) } },
        )
    }

    public fun submitEnrol(password: String) {
        val epoch = view.epoch
        val context = context(epoch)
        background {
            val key = core.enrol(password, context)
            foreground(onSkipped = { key?.fill(0) }) {
                if (key == null) report("show") else seal(key, epoch)
            }
        }
    }

    public fun submitCreate(form: CreateForm) {
        val epoch = view.epoch
        val context = context(epoch)
        val formJson = JSONObject()
            .put("enrolled", device.isEnrolled())
            .put("epoch", epoch)
            .put("email", form.email)
            .put("existing_account", form.existingAccount)
            .put("totp_code", form.totpCode)
            .toString()
        background {
            val answer = core.submit(formJson, form.accountPassword, form.password, form.confirmation)
            val made = answer?.let { LauncherView.parse(it) }
            val key = if (made?.effect == "enrol") core.enrol(form.password, context) else null
            foreground(onSkipped = { key?.fill(0) }) {
                show(made)
                if (key != null) seal(key, epoch)
            }
        }
    }

    /** Seals [key] under the device's key if the core still allows it, and wipes it whatever happens. */
    private fun seal(key: ByteArray, epoch: Long) {
        val allowed = ask("seal_requested") { put("epoch", epoch) }
        if (allowed?.effect != "seal") {
            key.fill(0)
            show(allowed)
            return
        }
        ask("prompt_started")
        device.enroll(
            activity = host.activity,
            rootKey = key,
            title = prompts.enrolTitle,
            negative = prompts.negative,
            onDone = {
                key.fill(0)
                report("sealed") { put("failure", JSONObject.NULL) }
            },
            onFailure = { failure ->
                key.fill(0)
                report("sealed") { put("failure", name(failure)) }
            },
        )
    }

    private fun name(failure: UnlockFailure): String = failure.name.lowercase()

    private fun context(epoch: Long): String =
        JSONObject().put("enrolled", device.isEnrolled()).put("epoch", epoch).toString()

    private fun ask(event: String, fill: JSONObject.() -> Unit = {}): LauncherView? {
        if (broken) return null
        val json = JSONObject().put("event", event).put("enrolled", device.isEnrolled())
        json.fill()
        return core.event(json.toString())?.let { LauncherView.parse(it) }
    }

    private fun report(event: String, fill: JSONObject.() -> Unit = {}) {
        show(ask(event, fill))
    }

    /** Draws [next]; an unreadable answer redraws what was there, so a disabled button comes back. */
    private fun show(next: LauncherView?) {
        if (next != null) view = next
        host.stateChanged()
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
