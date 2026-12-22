package com.orthiclabs.rightkit.android.unlock

import androidx.biometric.BiometricPrompt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class DeviceUnlockKeyTest {
    @Test
    fun rootKeyIsThirtyTwoBytes() {
        assertEquals(32, DeviceUnlockKey.ROOT_KEY_BYTES)
    }

    @Test
    fun wipingZeroesTheKeyAfterTheBlock() {
        val key = ByteArray(DeviceUnlockKey.ROOT_KEY_BYTES) { 5 }
        var seenLength = -1
        DeviceUnlockKey.wiping(key) { seenLength = it.size }
        assertEquals(DeviceUnlockKey.ROOT_KEY_BYTES, seenLength)
        assertTrue(key.all { it == 0.toByte() })
    }

    @Test
    fun wipingZeroesTheKeyWhenTheBlockThrows() {
        val key = ByteArray(DeviceUnlockKey.ROOT_KEY_BYTES) { 5 }
        assertThrows(IllegalStateException::class.java) {
            DeviceUnlockKey.wiping(key) { throw IllegalStateException("stopped") }
        }
        assertTrue(key.all { it == 0.toByte() })
    }

    @Test
    fun userCancelIsCancelled() {
        assertEquals(UnlockFailure.CANCELLED, failureForPromptError(BiometricPrompt.ERROR_USER_CANCELED))
    }

    @Test
    fun negativeButtonIsCancelled() {
        assertEquals(UnlockFailure.CANCELLED, failureForPromptError(BiometricPrompt.ERROR_NEGATIVE_BUTTON))
    }

    @Test
    fun promptCancelledBySystemIsCancelled() {
        assertEquals(UnlockFailure.CANCELLED, failureForPromptError(BiometricPrompt.ERROR_CANCELED))
    }

    @Test
    fun lockoutIsUnavailable() {
        assertEquals(UnlockFailure.UNAVAILABLE, failureForPromptError(BiometricPrompt.ERROR_LOCKOUT))
    }

    @Test
    fun permanentLockoutIsUnavailable() {
        assertEquals(UnlockFailure.UNAVAILABLE, failureForPromptError(BiometricPrompt.ERROR_LOCKOUT_PERMANENT))
    }

    @Test
    fun noEnrolledBiometricIsUnavailable() {
        assertEquals(UnlockFailure.UNAVAILABLE, failureForPromptError(BiometricPrompt.ERROR_NO_BIOMETRICS))
    }

    @Test
    fun missingHardwareIsUnavailable() {
        assertEquals(UnlockFailure.UNAVAILABLE, failureForPromptError(BiometricPrompt.ERROR_HW_NOT_PRESENT))
    }

    @Test
    fun timeoutIsFailedNotCancelled() {
        assertEquals(UnlockFailure.FAILED, failureForPromptError(BiometricPrompt.ERROR_TIMEOUT))
    }

    @Test
    fun unknownErrorCodeIsFailed() {
        assertEquals(UnlockFailure.FAILED, failureForPromptError(Int.MAX_VALUE))
    }
}
