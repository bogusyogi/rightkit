package com.orthiclabs.rightkit.android.provider

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CredentialListingTest {
    private val app = CallingApp("com.example.app", listOf("aa"), null)
    private val browser = CallingApp("com.example.browser", listOf("bb"), "https://example.com")
    private val rp = { _: String -> NativeCall.of("{\"ok\":true,\"rp_id\":\"example.com\"}") }

    @Test
    fun assetLinksAreFetchedOnlyForAnUnprivilegedCaller() {
        var sent = ""
        val keep = { json: String ->
            sent = json
            NativeCall.of(null)
        }
        CredentialListing.passkeys(app, "{}", rp, keep, { "links for $it" })
        assertEquals("links for example.com", JSONObject(sent).getString("asset_links"))
        CredentialListing.passkeys(browser, "{}", rp, keep, { throw AssertionError("must not fetch") })
        assertTrue(JSONObject(sent).isNull("asset_links"))
    }

    @Test
    fun aRefusedListShowsNothing() {
        val refused = "{\"ok\":false,\"candidates\":[{\"credential_id\":\"c1\"}],\"logins\":[{\"id\":\"i1\"}]}"
        assertTrue(CredentialListing.passkeys(app, "{}", rp, { NativeCall.of(refused) }, { null }).isEmpty())
        assertTrue(CredentialListing.logins(app, "fallback") { NativeCall.of(refused) }.isEmpty())
    }

    @Test
    fun namesFallBackAndEntriesWithNoIdAreDropped() {
        val listed = "{\"ok\":true,\"candidates\":[{\"credential_id\":\"\"}," +
            "{\"credential_id\":\"c1\",\"rp_id\":\"example.com\",\"user_name\":\" \"}]," +
            "\"logins\":[{\"username\":\"x\"},{\"id\":\"i1\",\"username\":\"\",\"title\":\"Title\"},{\"id\":\"i2\"}]}"
        val passkeys = CredentialListing.passkeys(app, "{}", rp, { NativeCall.of(listed) }, { null })
        assertEquals(listOf("c1"), passkeys.map { it.credentialId })
        assertEquals("example.com", passkeys[0].userName)
        assertEquals("example.com", passkeys[0].displayName)
        val logins = CredentialListing.logins(app, "fallback") { NativeCall.of(listed) }
        assertEquals(listOf("i1" to "Title", "i2" to "fallback"), logins.map { it.id to it.userName })
    }
}
