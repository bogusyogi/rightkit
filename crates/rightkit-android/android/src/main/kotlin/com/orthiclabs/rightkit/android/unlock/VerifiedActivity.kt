package com.orthiclabs.rightkit.android.unlock

import android.os.Bundle
import android.widget.Toast
import androidx.fragment.app.FragmentActivity
import com.orthiclabs.rightkit.android.provider.vaultBinding
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Base of an activity the system launches for the person to be verified: a worker thread for the native calls and the
 * network, and [VerifiedRunner] so a root key never outlives the call it was released for. It has no screen; the app's
 * manifest gives its subclass a theme, and the app supplies the prompt text. Its window is kept out of screenshots; a dialog
 * a subclass draws is shown with [ScreenProtection.show].
 */
public abstract class VerifiedActivity : FragmentActivity() {
    private val worker: ExecutorService = Executors.newSingleThreadExecutor()

    protected val threads: OperationThreads by lazy {
        OperationThreads(worker, { block -> runOnUiThread { block() } }, { isFinishing || isDestroyed })
    }

    protected val unlockDevice: UnlockDevice<FragmentActivity> by lazy { createUnlockDevice() }

    private val runner: VerifiedRunner<FragmentActivity> by lazy {
        VerifiedRunner(unlockDevice, this@VerifiedActivity, threads)
    }

    protected open fun createUnlockDevice(): UnlockDevice<FragmentActivity> =
        DeviceUnlockKey(this, vaultBinding.deviceUnlock)

    /** The cancel button of the biometric prompt. */
    protected open val promptNegative: String get() = getString(vaultBinding.promptNegative)

    /** What the person is told when the device is not set up. */
    protected open val notSetUpMessage: String get() = getString(vaultBinding.notSetUpMessage)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ScreenProtection.protect(window)
    }

    /** [VerifiedRunner.run] with this activity's prompt. A failure is explained where needed before [onFailure]. */
    protected fun <R> verify(
        title: String,
        subtitle: String?,
        call: (rootKey: ByteArray) -> R,
        onResult: (R) -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        runner.run(
            title = title,
            subtitle = subtitle,
            negative = promptNegative,
            call = call,
            onResult = onResult,
            onFailure = { failure ->
                explain(failure)
                onFailure(failure)
            },
        )
    }

    protected fun tell(message: CharSequence) {
        Toast.makeText(this, message, Toast.LENGTH_LONG).show()
    }

    /** Explains an unlock failure to the person where they need it, and says nothing for a cancel. */
    protected fun explain(failure: UnlockFailure) {
        if (PromptFailure.needsSetUp(failure)) tell(notSetUpMessage)
    }

    override fun onDestroy() {
        worker.shutdown()
        super.onDestroy()
    }
}
