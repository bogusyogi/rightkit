package com.orthiclabs.rightkit.android.provider

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CallerPreparationTest {
    private val links = "{\"statements\":[]}"

    private fun unreached(name: String): Nothing = throw AssertionError("$name must not be read on this path")

    @Test
    fun aPrivilegedBrowserIsAcceptedWithoutReadingTheRelyingParty() {
        val decision = CallerPreparation.decide(
            privileged = true,
            packageName = "com.example.browser",
            relyingPartyId = { unreached("relying party") },
            signerDigests = { unreached("signers") },
            bindingOf = { _, _, _ -> unreached("binding") },
            fetchLinks = { unreached("fetch") },
        )
        assertEquals(CallerDecision.Accepted(links = null), decision)
    }

    @Test
    fun anAppWithNoReadableRelyingPartyIsRefused() {
        val decision = CallerPreparation.decide(
            privileged = false,
            packageName = "com.example.app",
            relyingPartyId = { null },
            signerDigests = { unreached("signers") },
            bindingOf = { _, _, _ -> unreached("binding") },
            fetchLinks = { unreached("fetch") },
        )
        assertEquals(CallerDecision.Refused, decision)
    }

    @Test
    fun anAppWhoseAssetLinksCannotBeFetchedIsRefused() {
        val decision = CallerPreparation.decide(
            privileged = false,
            packageName = "com.example.app",
            relyingPartyId = { "example.com" },
            signerDigests = { unreached("signers") },
            bindingOf = { _, _, _ -> unreached("binding") },
            fetchLinks = { null },
        )
        assertEquals(CallerDecision.Refused, decision)
    }

    @Test
    fun anAppWithNoSigningCertificateIsRefused() {
        val decision = CallerPreparation.decide(
            privileged = false,
            packageName = "com.example.app",
            relyingPartyId = { "example.com" },
            signerDigests = { emptyList() },
            bindingOf = { _, _, _ -> unreached("binding") },
            fetchLinks = { links },
        )
        assertEquals(CallerDecision.Refused, decision)
    }

    @Test
    fun anAppWithTwoSigningCertificatesIsRefused() {
        val decision = CallerPreparation.decide(
            privileged = false,
            packageName = "com.example.app",
            relyingPartyId = { "example.com" },
            signerDigests = { listOf("aa", "bb") },
            bindingOf = { _, _, _ -> unreached("binding") },
            fetchLinks = { links },
        )
        assertEquals(CallerDecision.Refused, decision)
    }

    @Test
    fun anAppThatIsNotListedIsRefused() {
        val decision = CallerPreparation.decide(
            privileged = false,
            packageName = "com.example.app",
            relyingPartyId = { "example.com" },
            signerDigests = { listOf("aa") },
            bindingOf = { _, _, _ -> false },
            fetchLinks = { links },
        )
        assertEquals(CallerDecision.Refused, decision)
    }

    @Test
    fun aListedAppIsAcceptedWithItsLinksAndTheBindingArguments() {
        var seenPackage = ""
        var seenSigner = ""
        var seenLinks = ""
        val decision = CallerPreparation.decide(
            privileged = false,
            packageName = "com.example.app",
            relyingPartyId = { "example.com" },
            signerDigests = { listOf("aa") },
            bindingOf = { text, pkg, signer ->
                seenLinks = text
                seenPackage = pkg
                seenSigner = signer
                true
            },
            fetchLinks = { rpId ->
                assertEquals("example.com", rpId)
                links
            },
        )
        assertEquals(CallerDecision.Accepted(links = links), decision)
        assertEquals(links, seenLinks)
        assertEquals("com.example.app", seenPackage)
        assertEquals("aa", seenSigner)
        assertTrue(decision is CallerDecision.Accepted)
        assertFalse(decision == CallerDecision.Refused)
    }
}
