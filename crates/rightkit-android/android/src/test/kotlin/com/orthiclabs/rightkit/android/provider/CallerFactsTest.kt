package com.orthiclabs.rightkit.android.provider

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CallerFactsTest {
    @Test
    fun aCertificateDigestIsLowerCaseSha256Hex() {
        assertEquals(
            listOf("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            CallerFacts.digestsOf(listOf("abc".toByteArray())),
        )
    }

    @Test
    fun aCallerWithNoSigningInformationHasNoDigest() {
        assertTrue(CallerFacts.signerDigests(null).isEmpty())
    }

    @Test
    fun aFailedOrEmptyOriginReadIsNotPrivileged() {
        assertNull(CallerFacts.privilegedOrigin { throw IllegalStateException("bad allowlist") })
        assertNull(CallerFacts.privilegedOrigin { "" })
        assertNull(CallerFacts.privilegedOrigin { null })
        assertEquals("https://example.com", CallerFacts.privilegedOrigin { "https://example.com" })
    }

    @Test
    fun anUnprivilegedCallerCarriesNoOriginAndNoVerification() {
        val caller = CallingApp("com.example.app", listOf("aa"), null)
        val target = JSONObject(caller.targetJson())
        assertTrue(target.isNull("web_origin"))
        assertFalse(target.getBoolean("origin_framework_verified"))
        val facts = JSONObject(caller.callerJson(null, "links"))
        assertTrue(facts.isNull("privileged_origin"))
        assertTrue(facts.isNull("client_data_hash"))
        assertEquals("links", facts.getString("asset_links"))
        assertEquals("aa", facts.getJSONArray("signer_cert_sha256").getString(0))
    }

    @Test
    fun aPrivilegedCallerCarriesItsOriginAndHash() {
        val caller = CallingApp("com.example.browser", listOf("aa"), "https://example.com")
        val facts = JSONObject(caller.callerJson(byteArrayOf(-5, -1), null))
        assertEquals("https://example.com", facts.getString("privileged_origin"))
        assertEquals("-_8", facts.getString("client_data_hash"))
        assertTrue(facts.isNull("asset_links"))
        assertTrue(JSONObject(caller.targetJson()).getBoolean("origin_framework_verified"))
    }

    @Test
    fun anAutofillPageIsNeverMarkedVerified() {
        val target = JSONObject(
            CallerFacts.autofillTargetJson("com.example.app", listOf("aa"), "https://example.com", "{}"),
        )
        assertFalse(target.getBoolean("origin_framework_verified"))
        assertEquals("https://example.com", target.getString("web_origin"))
        assertEquals("{}", target.getString("allowlist"))
    }
}
