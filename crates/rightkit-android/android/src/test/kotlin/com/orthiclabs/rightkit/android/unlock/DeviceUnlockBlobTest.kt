package com.orthiclabs.rightkit.android.unlock

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class DeviceUnlockBlobTest {
    private val iv = ByteArray(DeviceUnlockBlob.IV_BYTES) { it.toByte() }
    private val tagBytes = DeviceUnlockBlob.TAG_BITS / 8

    @Test
    fun roundTripKeepsIvAndSealedBytes() {
        val sealed = ByteArray(32 + tagBytes) { 9 }
        val parts = requireNotNull(DeviceUnlockBlob.parse(DeviceUnlockBlob.encode(iv, sealed)))
        assertArrayEquals(iv, parts.iv)
        assertArrayEquals(sealed, parts.sealed)
    }

    @Test
    fun encodeWritesTheVersionFirst() {
        val encoded = DeviceUnlockBlob.encode(iv, ByteArray(tagBytes))
        assertEquals(DeviceUnlockBlob.VERSION, encoded[0])
    }

    @Test
    fun encodeRefusesAnIvOfAnyOtherLength() {
        assertThrows(IllegalArgumentException::class.java) {
            DeviceUnlockBlob.encode(ByteArray(DeviceUnlockBlob.IV_BYTES - 1), ByteArray(tagBytes))
        }
    }

    @Test
    fun emptyBlobIsRefused() {
        assertNull(DeviceUnlockBlob.parse(ByteArray(0)))
    }

    @Test
    fun blobWithIvAndTagButNoCiphertextIsRefused() {
        // One byte short of the first accepted size: version, IV and tag only.
        val bytes = byteArrayOf(DeviceUnlockBlob.VERSION) + iv + ByteArray(tagBytes)
        assertNull(DeviceUnlockBlob.parse(bytes))
    }

    @Test
    fun blobWithOneCiphertextByteIsAccepted() {
        val bytes = byteArrayOf(DeviceUnlockBlob.VERSION) + iv + ByteArray(tagBytes + 1)
        assertEquals(1, requireNotNull(DeviceUnlockBlob.parse(bytes)).sealed.size - tagBytes)
    }

    @Test
    fun blobOfAnotherVersionIsRefused() {
        val bytes = byteArrayOf(2) + iv + ByteArray(tagBytes + 4)
        assertNull(DeviceUnlockBlob.parse(bytes))
    }
}
