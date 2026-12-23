package com.orthiclabs.rightkit.android

import android.content.Context
import android.util.Base64
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec

/**
 * One secret string in `SharedPreferences`, sealed with AES-256-GCM under an `AndroidKeyStore` key.
 * The host supplies the preference file, the key alias and the two preference keys. Stored format:
 * the IV and the ciphertext with its tag, each as unwrapped Base64 under its own key; no AAD.
 *
 * Needs no [RightKit.init] and no native library.
 */
class KeystoreStringVault(
    context: Context,
    preferencesName: String,
    private val keyAlias: String,
    private val ivPreferenceKey: String,
    private val valuePreferenceKey: String,
) {
    private val prefs = context.applicationContext.getSharedPreferences(preferencesName, Context.MODE_PRIVATE)

    /** False when the value could not be sealed or written. */
    fun save(value: String): Boolean = try {
        val cipher = Cipher.getInstance(RightKitKeystore.TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, RightKitKeystore.getOrCreateKey(keyAlias))
        val sealed = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
        prefs.edit()
            .putString(ivPreferenceKey, Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
            .putString(valuePreferenceKey, Base64.encodeToString(sealed, Base64.NO_WRAP))
            .commit()
    } catch (error: Exception) {
        false
    }

    /** Null when nothing is stored or it cannot be opened. */
    fun load(): String? = try {
        val iv = prefs.getString(ivPreferenceKey, null) ?: return null
        val sealed = prefs.getString(valuePreferenceKey, null) ?: return null
        val cipher = Cipher.getInstance(RightKitKeystore.TRANSFORMATION)
        cipher.init(
            Cipher.DECRYPT_MODE,
            RightKitKeystore.getOrCreateKey(keyAlias),
            GCMParameterSpec(RightKitKeystore.TAG_BITS, Base64.decode(iv, Base64.NO_WRAP)),
        )
        String(cipher.doFinal(Base64.decode(sealed, Base64.NO_WRAP)), Charsets.UTF_8)
    } catch (error: Exception) {
        null
    }

    fun clear() {
        prefs.edit().remove(ivPreferenceKey).remove(valuePreferenceKey).apply()
    }
}
