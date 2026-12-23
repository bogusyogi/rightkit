package com.orthiclabs.rightkit.android.autofill

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AutofillRulesTest {
    @Test
    fun nothingIsOfferedIntoItselfOrBeforeEnrolment() {
        assertFalse(AutofillRules.mayOffer("own", "own") { true })
        assertFalse(AutofillRules.mayOffer("other", "own") { false })
        assertTrue(AutofillRules.mayOffer("other", "own") { true })
    }

    @Test
    fun nothingIsSavedFromItselfOrWithoutAPassword() {
        assertFalse(AutofillRules.maySave("own", "own", "synthetic"))
        assertFalse(AutofillRules.maySave("other", "own", ""))
        assertTrue(AutofillRules.maySave("other", "own", "synthetic"))
    }

    @Test
    fun aTitleIsThePageHostOrThePackage() {
        assertEquals("example.com", AutofillRules.loginTitle("https://example.com", "com.example.app"))
        assertEquals("com.example.app", AutofillRules.loginTitle(null, "com.example.app"))
    }

    @Test
    fun aLoginIsNamedByItsTitleAndUsername() {
        assertEquals("site (me)", AutofillRules.loginLabel("site", "me"))
        assertEquals("site", AutofillRules.loginLabel("site", " "))
    }
}
