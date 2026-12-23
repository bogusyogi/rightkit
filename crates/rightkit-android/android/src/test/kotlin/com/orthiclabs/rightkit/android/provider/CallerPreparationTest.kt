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

    @Test
    fun theEnginesAnswersDecideTheCaller() {
        fun decide(party: String, binding: String): CallerDecision =
            CallerPreparation.decideFromAnswers(
                privileged = false,
                packageName = "com.example.app",
                relyingParty = { NativeCall.of(party) },
                signerDigests = { listOf("aa") },
                appBinding = { _, _, _ -> NativeCall.of(binding) },
                fetchLinks = { links },
            )
        val party = """{"ok":true,"rp_id":"example.com"}"""
        val bound = """{"ok":true,"bound":true}"""
        assertEquals(CallerDecision.Accepted(links = links), decide(party, bound))
        assertEquals(CallerDecision.Refused, decide(party, """{"ok":true,"bound":false}"""))
        assertEquals(CallerDecision.Refused, decide(party, """{"ok":false,"bound":true}"""))
        assertEquals(CallerDecision.Refused, decide("""{"ok":false,"rp_id":"example.com"}""", bound))
    }
}
