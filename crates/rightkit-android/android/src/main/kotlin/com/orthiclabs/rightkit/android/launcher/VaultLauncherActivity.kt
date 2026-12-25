package com.orthiclabs.rightkit.android.launcher

import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.FrameLayout
import androidx.appcompat.app.AppCompatActivity
import androidx.fragment.app.FragmentActivity
import com.orthiclabs.rightkit.android.provider.NativeCall
import com.orthiclabs.rightkit.android.provider.vaultBinding
import com.orthiclabs.rightkit.android.unlock.DeviceUnlockKey
import com.orthiclabs.rightkit.android.unlock.ScreenProtection
import com.orthiclabs.rightkit.android.unlock.SecretFields
import com.orthiclabs.rightkit.android.unlock.UnlockController
import com.orthiclabs.rightkit.android.unlock.UnlockDevice
import com.orthiclabs.rightkit.android.unlock.UnlockHost
import com.orthiclabs.rightkit.android.unlock.UnlockPrompts
import com.orthiclabs.rightkit.android.vault.NativeVault
import com.orthiclabs.rightkit.android.vault.NativeVaultEngine
import org.json.JSONObject
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Base of the launcher screen of a vault app: it hosts the [UnlockController], keeps the window out of screenshots, locks when
 * the screen is left and asks the native vault for the two answers the controller needs. The app draws every view ([screen])
 * and supplies every word ([unlockPrompts]).
 */
public abstract class VaultLauncherActivity : AppCompatActivity(), UnlockHost<FragmentActivity> {
    private val worker: ExecutorService = Executors.newSingleThreadExecutor()
    private lateinit var root: FrameLayout

    protected lateinit var controller: UnlockController<FragmentActivity>
        private set

    protected open fun createUnlockDevice(): UnlockDevice<FragmentActivity> =
        DeviceUnlockKey(this, vaultBinding.deviceUnlock)

    protected abstract fun unlockPrompts(): UnlockPrompts

    /** A new view for the controller's current mode. Also called from `onCreate`. */
    protected abstract fun screen(): View

    final override val activity: FragmentActivity
        get() = this

    final override val gone: Boolean
        get() = isFinishing || isDestroyed

    final override fun runOnMain(block: () -> Unit) {
        runOnUiThread { block() }
    }

    final override fun stateChanged() {
        val view = screen()
        root.removeAllViews()
        root.addView(view, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ScreenProtection.protect(window)
        root = FrameLayout(this)
        setContentView(root)
        controller = UnlockController(
            device = createUnlockDevice(),
            host = this,
            prompts = unlockPrompts(),
            readAnswer = { key -> readAnswer(key) },
            enrolRootKey = { password, secret -> enrolRootKey(password, secret) },
            worker = worker,
        )
        controller.start(libraryMatches = NativeVaultEngine.abiMatches)
    }

    override fun onStop() {
        controller.lock()
        super.onStop()
    }

    override fun onDestroy() {
        worker.shutdown()
        super.onDestroy()
    }

    /** Takes the typed password and Secret Key, clears the fields, disables [submit] and hands both to the controller. */
    protected fun submitEnrol(passwordField: EditText?, secretField: EditText?, submit: View?) {
        val password = SecretFields.take(passwordField)
        val secret = SecretFields.take(secretField)
        submit?.isEnabled = false
        controller.submitEnrol(password, secret)
    }

    /** The list answer for the root key [key], or null when the vault refused. The controller wipes the key. */
    private fun readAnswer(key: ByteArray): JSONObject? {
        val answer = NativeCall.guarded { NativeVault.nativeFillItems(key) }
        return if (answer.ok) answer.json else null
    }

    /** The root key the vault gives for a password and Secret Key, or null when it refuses. The controller wipes it. */
    private fun enrolRootKey(password: String, secret: String): ByteArray? =
        NativeCall.linked { NativeVault.nativeEnrol(password, secret) }
}
