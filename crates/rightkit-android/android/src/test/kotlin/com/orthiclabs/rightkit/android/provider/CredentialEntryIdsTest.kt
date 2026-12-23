package com.orthiclabs.rightkit.android.provider

import org.junit.Assert.assertNotEquals
import org.junit.Test

class CredentialEntryIdsTest {
    @Test
    fun aPasskeyAndAPasswordWithOneIdAreDistinctEntries() {
        assertNotEquals(
            CredentialEntryIds.requestCode(CredentialEntryIds.KIND_PASSKEY, "id"),
            CredentialEntryIds.requestCode(CredentialEntryIds.KIND_PASSWORD, "id"),
        )
    }
}
