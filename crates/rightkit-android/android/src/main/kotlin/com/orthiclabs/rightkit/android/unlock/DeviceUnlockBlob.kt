package com.orthiclabs.rightkit.android.unlock

/**
 * The sealed-blob layout of [DeviceUnlockKey]: a version byte, the 12-byte IV the Keystore chose, then the ciphertext and its
 * 16-byte tag. Pure: no Android types, so the layout and its refusals are checked on the JVM.
 */
internal object DeviceUnlockBlob {
    const val VERSION: Byte = 1
    const val IV_BYTES = 12
    const val TAG_BITS = 128

    class Parts(val iv: ByteArray, val sealed: ByteArray)

    /** The parts of [bytes], or null when it is too short to hold an IV and a tag, or is of another version. */
    fun parse(bytes: ByteArray): Parts? {
        if (bytes.size <= 1 + IV_BYTES + TAG_BITS / 8 || bytes[0] != VERSION) return null
        return Parts(
            iv = bytes.copyOfRange(1, 1 + IV_BYTES),
            sealed = bytes.copyOfRange(1 + IV_BYTES, bytes.size),
        )
    }

    /** The blob bytes for [iv] and [sealed]. Refuses an IV of any other length. */
    fun encode(iv: ByteArray, sealed: ByteArray): ByteArray {
        require(iv.size == IV_BYTES) { "unexpected IV length" }
        return byteArrayOf(VERSION) + iv + sealed
    }
}
