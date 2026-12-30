package com.orthiclabs.rightkit.android.unlock

import androidx.biometric.BiometricManager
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
    fun aBiometricOnlyKeyNeedsItsOwnAuthenticationEveryTime() {
        for (sdk in listOf(28, 30, 35)) {
            val policy = unlockPolicy(sdk, allowDeviceCredential = false)
            assertEquals(UnlockPolicy(perUse = true, deviceCredential = false), policy)
            assertEquals(BiometricManager.Authenticators.BIOMETRIC_STRONG, promptAuthenticators(policy))
        }
    }

    @Test
    fun fromAndroid11TheScreenLockWorksWithAPerUseKey() {
        val policy = unlockPolicy(30, allowDeviceCredential = true)
        assertEquals(UnlockPolicy(perUse = true, deviceCredential = true), policy)
        assertEquals(
            BiometricManager.Authenticators.BIOMETRIC_STRONG or BiometricManager.Authenticators.DEVICE_CREDENTIAL,
            promptAuthenticators(policy),
        )
    }

    @Test
    fun beforeAndroid11TheScreenLockNeedsATimeBoundKey() {
        val policy = unlockPolicy(29, allowDeviceCredential = true)
        assertEquals(UnlockPolicy(perUse = false, deviceCredential = true), policy)
        assertEquals(
            BiometricManager.Authenticators.BIOMETRIC_WEAK or BiometricManager.Authenticators.DEVICE_CREDENTIAL,
            promptAuthenticators(policy),
        )
    }

    @Test
    fun noScreenLockIsUnavailable() {
        assertEquals(UnlockFailure.UNAVAILABLE, failureForPromptError(BiometricPrompt.ERROR_NO_DEVICE_CREDENTIAL))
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
