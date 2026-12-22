package com.orthiclabs.rightkit.android.provider

import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AssetLinksTest {
    @Test
    fun anOrdinaryLowerCaseHostIsFetchable() {
        assertTrue(AssetLinks.isFetchable("passkeys.example.com"))
    }

    @Test
    fun anUppercaseHostIsRefused() {
        assertFalse(AssetLinks.isFetchable("Example.com"))
    }

    @Test
    fun aUnicodeHostIsRefused() {
        assertFalse(AssetLinks.isFetchable("b\u00FCcher.example"))
    }

    @Test
    fun aSingleLabelHostIsRefused() {
        assertFalse(AssetLinks.isFetchable("localhost"))
    }

    @Test
    fun anEmptyHostIsRefused() {
        assertFalse(AssetLinks.isFetchable(""))
    }

    @Test
    fun aLabelThatStartsWithAHyphenIsRefused() {
        assertFalse(AssetLinks.isFetchable("-bad.example.com"))
    }

    @Test
    fun aHostLongerThan253CharactersIsRefused() {
        val label = "a".repeat(63)
        val host = "$label.$label.$label.$label"
        assertFalse(AssetLinks.isFetchable(host))
    }

    @Test
    fun aRefusedHostMakesNoRequestAndGivesNoText() {
        // A refused host returns before any connection is opened.
        assertNull(AssetLinks.fetch("Example.com"))
        assertNull(AssetLinks.fetch("localhost"))
    }
}
