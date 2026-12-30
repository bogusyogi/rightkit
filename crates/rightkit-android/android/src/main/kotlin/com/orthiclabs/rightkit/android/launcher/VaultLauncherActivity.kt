package com.orthiclabs.rightkit.android.launcher

import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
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
import com.orthiclabs.rightkit.android.unlock.UnlockDevice
import com.orthiclabs.rightkit.android.vault.NativeVault
import com.orthiclabs.rightkit.android.vault.NativeVaultEngine
import org.json.JSONObject
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Base of the launcher screen of a vault app: it hosts the [LauncherDriver], keeps the window out of screenshots, locks when
 * the screen is left and gives the driver the native screen state. The app draws every view ([screen])
 * and supplies every word ([unlockPrompts]).
 */
public abstract class VaultLauncherActivity : AppCompatActivity(), LauncherHost<FragmentActivity> {
    private val worker: ExecutorService = Executors.newSingleThreadExecutor()
    private lateinit var root: FrameLayout

    protected lateinit var driver: LauncherDriver<FragmentActivity>
        private set

    protected open fun createUnlockDevice(): UnlockDevice<FragmentActivity> =
        DeviceUnlockKey(this, vaultBinding.deviceUnlock)

    protected abstract fun unlockPrompts(): UnlockPrompts

    /** A new view of the driver's current view. Also called from `onCreate`. */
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
        driver = LauncherDriver(
            device = createUnlockDevice(),
            host = this,
            prompts = unlockPrompts(),
            core = NativeLauncherCore,
            worker = worker,
        )
        driver.start(libraryMatches = NativeVaultEngine.abiMatches)
    }

    override fun onStop() {
        driver.screenLeft()
        super.onStop()
    }

    override fun onDestroy() {
        worker.shutdown()
        super.onDestroy()
    }

    /** Takes the typed password, clears the field, disables [submit] and hands it to the driver. */
    protected fun submitEnrol(passwordField: EditText?, submit: View?) {
        val password = SecretFields.take(passwordField)
        submit?.isEnabled = false
        driver.submitEnrol(password)
    }

    /** As [submitEnrol], for a new vault. The three secret fields are cleared. */
    protected fun submitCreate(
        emailField: EditText?,
        accountPasswordField: EditText?,
        existingAccount: Boolean,
        totpField: EditText?,
        passwordField: EditText?,
        confirmField: EditText?,
        submit: View?,
    ) {
        val form = CreateForm(
            email = emailField?.text?.toString().orEmpty(),
            accountPassword = SecretFields.take(accountPasswordField),
            existingAccount = existingAccount,
            totpCode = totpField?.text?.toString().orEmpty(),
            password = SecretFields.take(passwordField),
            confirmation = SecretFields.take(confirmField),
        )
        submit?.isEnabled = false
        driver.submitCreate(form)
    }

    /**
     * Opens the system screen where the person makes this app a passkey and password provider (Android 14+). False when
     * the device has no such screen.
     */
    protected fun openProviderSettings(): Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE &&
            openSettings(Settings.ACTION_CREDENTIAL_PROVIDER)

    /** Opens the system screen where the person makes this app the autofill service. */
    protected fun openAutofillSettings(): Boolean = openSettings(Settings.ACTION_REQUEST_SET_AUTOFILL_SERVICE)

    private fun openSettings(action: String): Boolean =
        try {
            startActivity(Intent(action, Uri.parse("package:$packageName")))
            true
        } catch (e: ActivityNotFoundException) {
            false
        }
}

/** [LauncherCore] over the native library. A missing library or an unreadable answer is a null. */
private object NativeLauncherCore : LauncherCore {
    private fun answer(call: () -> String?): JSONObject? {
        val answered = NativeCall.guarded(call)
        return if (answered.ok) answered.json else null
    }

    override fun event(eventJson: String): JSONObject? = answer { NativeVault.nativeLauncher(eventJson) }

    override fun submit(formJson: String, accountPassword: String, password: String, confirmation: String): JSONObject? =
        answer { NativeVault.nativeLauncherSubmit(formJson, accountPassword, password, confirmation) }

    override fun open(rootKey: ByteArray, contextJson: String): JSONObject? =
        answer { NativeVault.nativeLauncherOpen(rootKey, contextJson) }

    override fun enrol(password: String, contextJson: String): ByteArray? =
        NativeCall.linked { NativeVault.nativeLauncherEnrol(password, contextJson) }
}
