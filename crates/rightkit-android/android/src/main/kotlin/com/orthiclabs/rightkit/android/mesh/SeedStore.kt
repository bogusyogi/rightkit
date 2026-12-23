package com.orthiclabs.rightkit.android.mesh

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The 32-byte mesh identity seed, sealed with AES-256-GCM under the AndroidKeyStore key named [alias]
 * and kept as [fileName] in the no-backup files directory. [alias] and [fileName] are the host's names;
 * [storeFailedMessage] is reported when the sealed seed cannot be written.
 */
internal class SeedStore(
    context: Context,
    fileName: String,
    private val alias: String,
    private val storeFailedMessage: String,
) {
    private val file = File(context.noBackupFilesDir, fileName)

    fun loadOrCreate(): ByteArray {
        if (file.exists()) {
            val raw = file.readBytes()
            val iv = raw.copyOfRange(0, IV_BYTES)
            val cipher = Cipher.getInstance(TRANSFORM)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, iv))
            return cipher.doFinal(raw, IV_BYTES, raw.size - IV_BYTES)
        }
        val seed = ByteArray(SEED_BYTES).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.iv + cipher.doFinal(seed)
        val tmp = File(file.parentFile, file.name + ".tmp")
        tmp.writeBytes(sealed)
        if (!tmp.renameTo(file)) {
            tmp.delete()
            seed.fill(0)
            throw MeshLinkException("keystore", storeFailedMessage)
        }
        return seed
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return generator.generateKey()
    }

    private companion object {
        const val TRANSFORM = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128
        const val SEED_BYTES = 32
    }
}
