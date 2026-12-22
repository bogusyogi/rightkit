package com.orthiclabs.rightkit.android.unlock

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.AtomicFile
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Why a device unlock step did not produce a key. No variant carries key material. */
public enum class UnlockFailure {
    /** This device has not enrolled device unlock. */
    NOT_ENROLLED,

    /** The enrolled biometrics changed or the key is gone: the blob was retired; a password and Secret Key are the way back. */
    INVALIDATED,

    /** The person dismissed the prompt. */
    CANCELLED,

    /** No strong biometric is available or the prompt cannot run (lockout, hardware, no activity). */
    UNAVAILABLE,

    /** The prompt failed, or the key did not open the blob. */
    FAILED,
}

/**
 * The app's names for one device unlock. [keyAlias] names the Keystore key, [directory] and [blobName] the sealed blob under
 * the app's private files directory, and [aad] is the associated data the blob is sealed with. Changing any of them makes an
 * existing enrolment unreadable, so an app fixes them once.
 */
public class DeviceUnlockConfig(
    public val keyAlias: String,
    public val directory: String,
    public val blobName: String,
    public val aad: ByteArray,
)

/**
 * What the unlock controller needs from the device. [A] is the activity type the prompts attach to. [DeviceUnlockKey] is the
 * Android implementation.
 */
public interface UnlockDevice<A : Any> {
    /** Whether a sealed blob and its key both exist. */
    public fun isEnrolled(): Boolean

    /** Whether a strong biometric is enrolled and usable right now. */
    public fun canAuthenticate(): Boolean

    /**
     * Prompts for the person and gives [onKey] the 32-byte root key. The callback owns the array and must wipe it. Exactly one of
     * [onKey] and [onFailure] is called, on the main thread.
     */
    public fun unlock(
        activity: A,
        title: String,
        subtitle: String?,
        negative: String,
        onKey: (ByteArray) -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    )

    /**
     * Creates a fresh key, prompts for the person, and seals [rootKey] under it. Replaces an earlier enrolment. The caller wipes
     * [rootKey] afterwards. Exactly one of [onDone] and [onFailure] is called, on the main thread.
     */
    public fun enroll(
        activity: A,
        rootKey: ByteArray,
        title: String,
        negative: String,
        onDone: () -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    )
}

/**
 * The device unlock key: a 256-bit AES-GCM key in the Android Keystore that wraps a local copy of the root key, released only by
 * a `BiometricPrompt` with a `CryptoObject`.
 *
 * Key policy (each line is a documented `KeyGenParameterSpec` setting):
 *  - `setUserAuthenticationRequired(true)` with a validity duration of 0 (API 30+ `setUserAuthenticationParameters(0,
 *    AUTH_BIOMETRIC_STRONG)`) or -1 (API 28 and 29): **authentication for every use**, strong biometric only. There is no device
 *    credential fallback: a device PIN with a `CryptoObject` is not supported below API 30. The fallback is the app's password
 *    path.
 *  - `setInvalidatedByBiometricEnrollment(true)`: a new fingerprint or face enrolment makes the key unusable
 *    (`KeyPermanentlyInvalidatedException`), which retires the blob.
 *  - `setIsStrongBoxBacked(true)` first, falling back to the TEE-backed Keystore when the device has no StrongBox.
 *
 * Not claimed: that the key protects against a fully compromised OS, or that a device whose only biometric is "weak" face
 * unlock is hardware protected: such a device cannot create this key and gets [UnlockFailure.UNAVAILABLE].
 *
 * The blob (`<files>/<directory>/<blobName>`) is laid out by [DeviceUnlockBlob] and is sealed with [DeviceUnlockConfig.aad]
 * as associated data. The app should exclude it from backup and device transfer: a restored blob cannot be opened without its
 * Keystore key.
 */
public class DeviceUnlockKey(
    private val context: Context,
    private val config: DeviceUnlockConfig,
) : UnlockDevice<FragmentActivity> {
    private val file: File get() = File(File(context.filesDir, config.directory), config.blobName)

    override fun isEnrolled(): Boolean = file.exists() && existingKey() != null

    override fun canAuthenticate(): Boolean =
        BiometricManager.from(context).canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
            BiometricManager.BIOMETRIC_SUCCESS

    override fun unlock(
        activity: FragmentActivity,
        title: String,
        subtitle: String?,
        negative: String,
        onKey: (ByteArray) -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        val key = existingKey()
        val blob = readBlob()
        if (key == null || blob == null) {
            onFailure(UnlockFailure.NOT_ENROLLED)
            return
        }
        val cipher = try {
            Cipher.getInstance(TRANSFORMATION).also {
                it.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(DeviceUnlockBlob.TAG_BITS, blob.iv))
            }
        } catch (e: KeyPermanentlyInvalidatedException) {
            retire()
            onFailure(UnlockFailure.INVALIDATED)
            return
        } catch (e: GeneralSecurityException) {
            onFailure(UnlockFailure.FAILED)
            return
        }
        prompt(activity, title, subtitle, negative, cipher, onFailure) { authorised ->
            try {
                authorised.updateAAD(config.aad)
                onKey(authorised.doFinal(blob.sealed))
            } catch (e: KeyPermanentlyInvalidatedException) {
                // A biometric change can surface here, after the prompt, not only in init(): retire the blob the same way.
                retire()
                onFailure(UnlockFailure.INVALIDATED)
            } catch (e: GeneralSecurityException) {
                onFailure(UnlockFailure.FAILED)
            }
        }
    }

    override fun enroll(
        activity: FragmentActivity,
        rootKey: ByteArray,
        title: String,
        negative: String,
        onDone: () -> Unit,
        onFailure: (UnlockFailure) -> Unit,
    ) {
        if (rootKey.size != ROOT_KEY_BYTES) {
            onFailure(UnlockFailure.FAILED)
            return
        }
        if (!canAuthenticate()) {
            onFailure(UnlockFailure.UNAVAILABLE)
            return
        }
        val cipher = try {
            val key = generateKey()
            // generateKey() has already removed the old key, so the old blob can no longer open. Drop it now, whatever the
            // outcome of this prompt, so the state says "not enrolled" instead of an unusable enrolment.
            AtomicFile(file).delete()
            Cipher.getInstance(TRANSFORMATION).also { it.init(Cipher.ENCRYPT_MODE, key) }
        } catch (e: GeneralSecurityException) {
            onFailure(UnlockFailure.FAILED)
            return
        }
        prompt(activity, title, null, negative, cipher, onFailure) { authorised ->
            try {
                authorised.updateAAD(config.aad)
                val sealed = authorised.doFinal(rootKey)
                writeBlob(authorised.iv, sealed)
                onDone()
            } catch (e: GeneralSecurityException) {
                onFailure(UnlockFailure.FAILED)
            } catch (e: IOException) {
                onFailure(UnlockFailure.FAILED)
            }
        }
    }

    private fun prompt(
        activity: FragmentActivity,
        title: String,
        subtitle: String?,
        negative: String,
        cipher: Cipher,
        onFailure: (UnlockFailure) -> Unit,
        onAuthorised: (Cipher) -> Unit,
    ) {
        val callback = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val authorised = result.cryptoObject?.cipher
                if (authorised == null) onFailure(UnlockFailure.FAILED) else onAuthorised(authorised)
            }

            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                onFailure(failureForPromptError(errorCode))
            }
            // onAuthenticationFailed (one wrong finger) is not final: the prompt stays up and retries.
        }
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .apply { if (subtitle != null) setSubtitle(subtitle) }
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            .setNegativeButtonText(negative)
            .build()
        try {
            BiometricPrompt(activity, ContextCompat.getMainExecutor(activity), callback)
                .authenticate(info, BiometricPrompt.CryptoObject(cipher))
        } catch (e: IllegalStateException) {
            onFailure(UnlockFailure.UNAVAILABLE)
        }
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance(PROVIDER).apply { load(null) }

    private fun existingKey(): SecretKey? =
        try {
            keyStore().getKey(config.keyAlias, null) as? SecretKey
        } catch (e: GeneralSecurityException) {
            null
        }

    private fun generateKey(): SecretKey {
        keyStore().deleteEntry(config.keyAlias)
        return try {
            generate(strongBox = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P)
        } catch (e: StrongBoxUnavailableException) {
            generate(strongBox = false)
        }
    }

    private fun generate(strongBox: Boolean): SecretKey {
        val spec = KeyGenParameterSpec.Builder(
            config.keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            // Timeout 0: every use needs a fresh authentication, strong biometric only.
            spec.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            // API 28 and 29: -1 means every use needs a fingerprint (or strong biometric) authentication.
            @Suppress("DEPRECATION")
            spec.setUserAuthenticationValidityDurationSeconds(-1)
        }
        if (strongBox) spec.setIsStrongBoxBacked(true)
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
        generator.init(spec.build())
        return generator.generateKey()
    }

    private fun readBlob(): DeviceUnlockBlob.Parts? {
        val bytes = try {
            AtomicFile(file).readFully()
        } catch (e: IOException) {
            return null
        }
        return DeviceUnlockBlob.parse(bytes)
    }

    private fun writeBlob(iv: ByteArray, sealed: ByteArray) {
        // Encoded before the write starts, so a refused IV leaves no open stream.
        val bytes = DeviceUnlockBlob.encode(iv, sealed)
        val target = file
        target.parentFile?.mkdirs()
        val atomic = AtomicFile(target)
        val out = atomic.startWrite()
        try {
            out.write(bytes)
            atomic.finishWrite(out)
        } catch (e: IOException) {
            atomic.failWrite(out)
            throw e
        }
    }

    /** The key can never open the blob again: remove both so the app offers enrolment again. */
    private fun retire() {
        try {
            keyStore().deleteEntry(config.keyAlias)
        } catch (e: GeneralSecurityException) {
            // The blob is removed below either way; without it the key alone unlocks nothing.
        }
        AtomicFile(file).delete()
    }

    public companion object {
        /** The length of the root key this class seals. */
        public const val ROOT_KEY_BYTES: Int = 32
        private const val PROVIDER = "AndroidKeyStore"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"

        /** Runs [block] with the root key and wipes the array afterwards, whatever happens. */
        public inline fun <T> wiping(key: ByteArray, block: (ByteArray) -> T): T =
            try {
                block(key)
            } finally {
                key.fill(0)
            }
    }
}

/**
 * The failure a biometric prompt error stands for. A cancel is [UnlockFailure.CANCELLED]; no biometric, hardware or lockout is
 * [UnlockFailure.UNAVAILABLE]; anything else is [UnlockFailure.FAILED].
 */
internal fun failureForPromptError(errorCode: Int): UnlockFailure =
    when (errorCode) {
        BiometricPrompt.ERROR_USER_CANCELED,
        BiometricPrompt.ERROR_NEGATIVE_BUTTON,
        BiometricPrompt.ERROR_CANCELED,
        -> UnlockFailure.CANCELLED

        BiometricPrompt.ERROR_HW_NOT_PRESENT,
        BiometricPrompt.ERROR_HW_UNAVAILABLE,
        BiometricPrompt.ERROR_NO_BIOMETRICS,
        BiometricPrompt.ERROR_LOCKOUT,
        BiometricPrompt.ERROR_LOCKOUT_PERMANENT,
        -> UnlockFailure.UNAVAILABLE

        else -> UnlockFailure.FAILED
    }
