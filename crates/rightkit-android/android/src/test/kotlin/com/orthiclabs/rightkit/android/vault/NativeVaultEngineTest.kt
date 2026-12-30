package com.orthiclabs.rightkit.android.vault

import org.junit.Assert.assertFalse
import org.junit.Test

// A JVM test has no native library, which is the case to refuse.
class NativeVaultEngineTest {
    @Test
    fun withoutTheLibraryEveryCallIsARefusal() {
        assertFalse(NativeVaultEngine.abiMatches)
        assertFalse(NativeVaultEngine.listLogins(ByteArray(32), "{}").ok)
        assertFalse(NativeVaultEngine.relyingParty(1, "{}").ok)
        assertFalse(NativeVaultEngine.accountSignIn("{}", "a", "b").ok)
        assertFalse(NativeVaultEngine.joinBegin("a", "b", "", "c").ok)
        assertFalse(NativeVaultEngine.joinStep(null).ok)
        assertFalse(NativeVaultEngine.joinClose().ok)
        assertFalse(NativeVaultEngine.cloudflareBegin("a", "b").ok)
        assertFalse(NativeVaultEngine.cloudflareFinish("a", "b").ok)
        assertFalse(NativeVaultEngine.accountRecover("a", "b", "c").ok)
        assertFalse(NativeVaultEngine.recoverBindEmail("a", "b", "c").ok)
        assertFalse(NativeVaultEngine.syncPass(ByteArray(32), ByteArray(64), "{}").ok)
        assertFalse(NativeVaultEngine.accountWipe().ok)
    }
}
