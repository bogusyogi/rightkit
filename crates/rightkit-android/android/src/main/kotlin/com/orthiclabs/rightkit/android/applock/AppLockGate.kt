package com.orthiclabs.rightkit.android.applock

import android.content.Context
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_WEAK
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity

/**
 * The stored on/off flag of an app lock, and the biometric or device-credential prompt that releases it.
 * Holds no UI state: the host reads the outcome through the callbacks of [unlock].
 *
 * [preferencesName] and [enabledKey] are the host's own preference file and key.
 */
public class AppLockGate(
    context: Context,
    preferencesName: String,
    private val enabledKey: String,
) {
    private val prefs = context.getSharedPreferences(preferencesName, Context.MODE_PRIVATE)
    private var prompting = false

    public fun storedEnabled(): Boolean = prefs.getBoolean(enabledKey, false)

    public fun storeEnabled(on: Boolean) {
        prefs.edit().putBoolean(enabledKey, on).apply()
    }

    /**
     * Returns true when no usable authenticator exists, so the host should treat the app as unlocked
     * without a prompt. Otherwise shows one prompt titled [title] (returns false; a prompt already
     * showing is not started again) and reports the result through [onSucceeded] or [onFailed].
     */
    public fun unlock(
        activity: FragmentActivity,
        title: String,
        onSucceeded: () -> Unit,
        onFailed: () -> Unit,
    ): Boolean {
        if (BiometricManager.from(activity).canAuthenticate(AUTHENTICATORS) != BiometricManager.BIOMETRIC_SUCCESS) {
            return true
        }
        if (prompting) return false
        prompting = true
        val prompt = BiometricPrompt(
            activity,
            ContextCompat.getMainExecutor(activity),
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    prompting = false
                    onSucceeded()
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    prompting = false
                    onFailed()
                }
            },
        )
        prompt.authenticate(
            BiometricPrompt.PromptInfo.Builder()
                .setTitle(title)
                .setAllowedAuthenticators(AUTHENTICATORS)
                .build()
        )
        return false
    }

    private companion object {
        val AUTHENTICATORS: Int = BIOMETRIC_WEAK or DEVICE_CREDENTIAL
    }
}
